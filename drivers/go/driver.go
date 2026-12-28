// Package assay is the Go side of Assay's driver protocol (spec/bindings/driver.md).
//
// A subject is ordinary Go: structs for records, named string types for enums without values,
// a struct per component whose fields are its parameters, and a method per operation. Go's
// encoding/json does the decoding, so a field matches the spec's name case-insensitively
// (`Steps` takes `"steps"`), or by its `json` tag. An operation's method is the spec's name
// with its first letter upper-cased (`price` is `Price`); its parameters come in the spec's
// order, since Go keeps no parameter names at run time. A fallible operation returns
// `(T, error)`; the spec's `Err(v)` is `assay.Err(v)`, also when wrapped with `%w`.
//
//	type Binomial struct{ Steps uint32 }
//
//	func (b Binomial) Price(o OptionSpec, m Market) (float64, error) {
//	    if o.Expiry <= 0 {
//	        return 0, assay.Err(Expired)
//	    }
//	    …
//	}
//
//	func main() { assay.Serve(map[string]any{"Binomial": Binomial{}}) }
//
// Any other error, and any panic, is a `panic` reply, which fails the check with the message.
package assay

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"reflect"
	"runtime"
	"strings"
	"unicode"
)

// Protocol is the version this driver speaks.
const Protocol = 1

// SpecErr carries the spec's `Err(value)`.
type SpecErr struct{ Value any }

func (e *SpecErr) Error() string { return fmt.Sprintf("Err(%v)", e.Value) }

// Err returns the spec's `Err(value)` as a Go error.
func Err(value any) error { return &SpecErr{value} }

type request struct {
	Protocol  *int            `json:"protocol"`
	Component string          `json:"component"`
	Params    json.RawMessage `json:"params"`
	Op        string          `json:"op"`
	Args      orderedArgs     `json:"args"`
}

// orderedArgs keeps the arguments in the order the request gives them: the spec's.
type orderedArgs []json.RawMessage

func (a *orderedArgs) UnmarshalJSON(b []byte) error {
	dec := json.NewDecoder(strings.NewReader(string(b)))
	if t, err := dec.Token(); err != nil || t != json.Delim('{') {
		return fmt.Errorf("args is not an object")
	}
	for dec.More() {
		if _, err := dec.Token(); err != nil { // the name
			return err
		}
		var v json.RawMessage
		if err := dec.Decode(&v); err != nil {
			return err
		}
		*a = append(*a, v)
	}
	return nil
}

var errorType = reflect.TypeOf((*error)(nil)).Elem()

func exported(op string) string {
	r := []rune(op)
	r[0] = unicode.ToUpper(r[0])
	return string(r)
}

// Handle answers one request line.
func Handle(subjects map[string]any, line []byte) (reply map[string]any) {
	var req request
	if err := json.Unmarshal(line, &req); err != nil {
		return map[string]any{"panic": "invalid JSON request: " + err.Error()}
	}
	if req.Protocol != nil {
		return map[string]any{"protocol": Protocol}
	}
	defer func() {
		if p := recover(); p != nil {
			reply = map[string]any{"panic": fmt.Sprintf("panic: %v%s", p, where())}
		}
	}()
	fn, err := target(subjects, req)
	if err != nil {
		return map[string]any{"panic": err.Error()}
	}
	t := fn.Type()
	if t.NumIn() != len(req.Args) {
		return map[string]any{"panic": fmt.Sprintf("%s takes %d arguments, the request has %d", req.Op, t.NumIn(), len(req.Args))}
	}
	in := make([]reflect.Value, len(req.Args))
	for i, raw := range req.Args {
		v := reflect.New(t.In(i))
		if err := json.Unmarshal(raw, v.Interface()); err != nil {
			return map[string]any{"panic": fmt.Sprintf("argument %d of %s: %v", i+1, req.Op, err)}
		}
		in[i] = v.Elem()
	}
	out := fn.Call(in)
	if n := len(out); n > 0 && t.Out(n-1) == errorType {
		if e, _ := out[n-1].Interface().(error); e != nil {
			var spec *SpecErr
			if errors.As(e, &spec) {
				return map[string]any{"err": spec.Value}
			}
			return map[string]any{"panic": e.Error()}
		}
		out = out[:n-1]
	}
	switch len(out) {
	case 0:
		return map[string]any{"ok": nil}
	case 1:
		return map[string]any{"ok": out[0].Interface()}
	}
	return map[string]any{"panic": fmt.Sprintf("%s returns %d values", req.Op, len(out))}
}

// target is the function to call: a component's method, built from its params, or a sketch
// function.
func target(subjects map[string]any, req request) (reflect.Value, error) {
	name := req.Component
	if name == "" {
		f, ok := subjects[req.Op]
		if !ok {
			return reflect.Value{}, fmt.Errorf("the subject has no function `%s`", req.Op)
		}
		return reflect.ValueOf(f), nil
	}
	proto, ok := subjects[name]
	if !ok {
		return reflect.Value{}, fmt.Errorf("the subject has no component `%s`", name)
	}
	c := reflect.New(reflect.TypeOf(proto))
	if len(req.Params) > 0 {
		if err := json.Unmarshal(req.Params, c.Interface()); err != nil {
			return reflect.Value{}, fmt.Errorf("params of %s: %v", name, err)
		}
	}
	m := c.MethodByName(exported(req.Op))
	if !m.IsValid() {
		return reflect.Value{}, fmt.Errorf("%s has no method `%s`", name, exported(req.Op))
	}
	return m, nil
}

// where names the subject's line that panicked.
func where() string {
	pcs := make([]uintptr, 32)
	frames := runtime.CallersFrames(pcs[:runtime.Callers(3, pcs)])
	for {
		f, more := frames.Next()
		if !strings.HasPrefix(f.Function, "runtime.") && !strings.HasPrefix(f.Function, "reflect.") &&
			!strings.HasPrefix(f.Function, "assaydriver.Handle") && !strings.HasPrefix(f.Function, "assaydriver.where") {
			return fmt.Sprintf(" (%s:%d)", f.File[strings.LastIndex(f.File, "/")+1:], f.Line)
		}
		if !more {
			return ""
		}
	}
}

// encode writes a reply; a non-finite number is a panic, as JSON can't carry it.
func encode(w io.Writer, reply map[string]any) {
	b, err := json.Marshal(reply)
	if err != nil {
		msg := err.Error()
		var unsupported *json.UnsupportedValueError
		if errors.As(err, &unsupported) {
			msg = "returned " + unsupported.Str + ", which JSON can't carry"
		}
		b, _ = json.Marshal(map[string]any{"panic": msg})
	}
	w.Write(append(b, '\n'))
}

// Serve answers requests, one JSON line each, until stdin closes. `subjects` maps a
// component's name to a value of its struct type, and a sketch function's name to the
// function.
func Serve(subjects map[string]any) {
	out := bufio.NewWriter(os.Stdout)
	// Whatever the subject prints goes to stderr, so it can't break the protocol.
	os.Stdout = os.Stderr
	in := bufio.NewScanner(os.Stdin)
	in.Buffer(make([]byte, 1<<20), 1<<30)
	for in.Scan() {
		line := in.Bytes()
		if len(strings.TrimSpace(string(line))) == 0 {
			continue
		}
		encode(out, Handle(subjects, line))
		out.Flush()
	}
}
