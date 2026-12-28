// Tests for assay_driver.hpp: `make test` in this directory.

#include <cassert>
#include <cstdio>
#include <stdexcept>
#include <string>
#include <vector>

#include "assay_driver.hpp"

enum class Right { Call, Put };
ASSAY_ENUM(Right, Call, Put)

struct Leg {
    Right right;
    double strike;
    std::vector<int> lots;
};
ASSAY_RECORD(Leg, right, strike, lots)

struct Book {
    int scale;
    double total(const std::vector<Leg>& legs) const {
        double t = 0;
        for (const auto& l : legs) t += l.strike;
        return scale * t;
    }
    Leg first(const std::vector<Leg>& legs) const {
        if (legs.empty()) throw assay::Err(std::string("Empty"));
        return legs[0];
    }
    int minus(int x, int y) const { return x - y; }
    std::uint64_t seed(std::uint64_t s) const { return s; }
    double broken() const { throw std::runtime_error("disk on fire"); }
    double infinite() const { return 1.0 / 0.0; }
};
ASSAY_RECORD(Book, scale)

int twice(int x) { return 2 * x; }

static int failures = 0;

static void expect(const assay::Subjects& s, const std::string& request, const std::string& want) {
    std::string got = assay::dump(s.handle(assay::parse(request)));
    if (got != want) {
        std::fprintf(stderr, "%s\n  got  %s\n  want %s\n", request.c_str(), got.c_str(), want.c_str());
        ++failures;
    }
}

static void expect_panic(const assay::Subjects& s, const std::string& request, const std::string& has) {
    assay::Json r = s.handle(assay::parse(request));
    std::string got = assay::dump(r);
    if (r.fields.empty() || r.fields[0].first != "panic" || got.find(has) == std::string::npos) {
        std::fprintf(stderr, "%s\n  got  %s\n  want a panic naming %s\n", request.c_str(), got.c_str(), has.c_str());
        ++failures;
    }
}

int main() {
    assay::Subjects s;
    s.component<Book>("Book")
        .op("total", &Book::total)
        .op("first", &Book::first)
        .op("minus", &Book::minus)
        .op("seed", &Book::seed)
        .op("broken", &Book::broken)
        .op("infinite", &Book::infinite);
    s.function("twice", &twice);

    std::string leg = R"({"right":"Call","strike":10.5,"lots":[1,2]})";
    expect(s, R"({"protocol":1,"package":"p"})", R"({"protocol":1})");
    expect(s, R"({"component":"Book","params":{"scale":2},"op":"total","args":{"legs":[)" + leg + "," + leg + "]}}",
           R"({"ok":42})");
    expect(s, R"({"component":"Book","params":{"scale":1},"op":"first","args":{"legs":[)" + leg + "]}}",
           R"({"ok":{"right":"Call","strike":10.5,"lots":[1,2]}})");
    expect(s, R"({"component":"Book","params":{"scale":1},"op":"first","args":{"legs":[]}})", R"({"err":"Empty"})");
    expect(s, R"({"component":"Book","params":{"scale":1},"op":"minus","args":{"x":5,"y":2}})", R"({"ok":3})");
    expect(s, R"({"component":"Book","params":{"scale":1},"op":"seed","args":{"s":18446744073709551615}})",
           R"({"ok":18446744073709551615})");
    expect(s, R"({"component":"","op":"twice","args":{"x":4}})", R"({"ok":8})");
    expect_panic(s, R"({"component":"Book","params":{"scale":1},"op":"total","args":{"legs":[{"right":"Put","strike":"x","lots":[]}]}})",
                 "expected a number");
    expect_panic(s, R"({"component":"Book","params":{"scale":1},"op":"broken","args":{}})", "disk on fire");
    expect_panic(s, R"({"component":"Book","params":{"scale":1},"op":"infinite","args":{}})", "can't carry");
    expect_panic(s, R"({"component":"Nope","op":"x","args":{}})", "no operation `Nope.x`");
    expect_panic(s, R"({"component":"Book","params":{"scale":1},"op":"minus","args":{"x":1}})", "takes 2 arguments");
    expect_panic(s, R"({"component":"Book","params":{"scale":1},"op":"first","args":{"legs":[{"right":"Sideways","strike":1,"lots":[]}]}})",
                 "no variant `Sideways`");

    bool threw = false;
    try {
        assay::parse("{\"a\":");
    } catch (const std::invalid_argument&) {
        threw = true;
    }
    assert(threw);
    assert(assay::dump(assay::parse(R"({"s":"a\nb\"c"})")) == R"({"s":"a\nb\"c"})");
    assert(assay::parse(R"("\u00e9\ud83d\ude00")").text == "\xc3\xa9\xf0\x9f\x98\x80");

    if (failures) return 1;
    std::puts("ok");
    return 0;
}
