package assay

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"strings"
	"testing"
)

type Right string

const (
	Call Right = "Call"
	Put  Right = "Put"
)

type Leg struct {
	Right  Right
	Strike float64
	Lots   []int
}

type Book struct{ Scale int }

func (b Book) Total(legs []Leg) float64 {
	t := 0.0
	for _, l := range legs {
		t += l.Strike
	}
	return float64(b.Scale) * t
}

func (b Book) First(legs []Leg) (Leg, error) {
	if len(legs) == 0 {
		return Leg{}, fmt.Errorf("book: %w", Err("Empty"))
	}
	return legs[0], nil
}

func (b Book) Minus(x, y int) int { return x - y }
func (b Book) Broken() error      { return errors.New("disk on fire") }
func (b Book) Panics() int        { var m map[string]int; m["x"] = 1; return 0 }
func (b Book) Infinite() float64  { return math.Inf(1) }

func double(x int) int { return 2 * x }

var subjects = map[string]any{"Book": Book{}, "double": double}

func reply(t *testing.T, line string) string {
	t.Helper()
	var b bytes.Buffer
	encode(&b, Handle(subjects, []byte(line)))
	return strings.TrimSpace(b.String())
}

func TestDriver(t *testing.T) {
	leg := `{"right":"Call","strike":10,"lots":[1,2]}`
	cases := []struct{ req, want string }{
		{`{"protocol":1,"package":"p"}`, `{"protocol":1}`},
		{`{"component":"Book","params":{"scale":3},"op":"total","args":{"legs":[` + leg + `,` + leg + `]}}`, `{"ok":60}`},
		{`{"component":"Book","params":{"scale":1},"op":"first","args":{"legs":[` + leg + `]}}`, `{"ok":{"Right":"Call","Strike":10,"Lots":[1,2]}}`},
		{`{"component":"Book","params":{"scale":1},"op":"first","args":{"legs":[]}}`, `{"err":"Empty"}`},
		{`{"component":"Book","params":{},"op":"minus","args":{"x":5,"y":2}}`, `{"ok":3}`},
		{`{"component":"","op":"double","args":{"x":4}}`, `{"ok":8}`},
	}
	for _, c := range cases {
		if got := reply(t, c.req); got != c.want {
			t.Errorf("%s\n got %s\nwant %s", c.req, got, c.want)
		}
	}
	panics := []struct{ req, has string }{
		{`{"component":"Book","params":{},"op":"broken","args":{}}`, "disk on fire"},
		{`{"component":"Book","params":{},"op":"panics","args":{}}`, "driver_test.go"},
		{`{"component":"Book","params":{},"op":"infinite","args":{}}`, "+Inf"},
		{`{"component":"Nope","op":"x","args":{}}`, "no component `Nope`"},
		{`{"component":"Book","params":{},"op":"total","args":{"legs":"x"}}`, "argument 1 of total"},
		{`not json`, "invalid JSON"},
	}
	for _, c := range panics {
		got := reply(t, c.req)
		var r map[string]string
		if err := json.Unmarshal([]byte(got), &r); err != nil || !strings.Contains(r["panic"], c.has) {
			t.Errorf("%s\n got %s\nwant a panic naming %q", c.req, got, c.has)
		}
	}
}
