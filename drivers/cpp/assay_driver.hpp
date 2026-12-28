// The C++ side of Assay's driver protocol (spec/bindings/driver.md). One header, C++17, no
// dependencies.
//
// C++ has no reflection, so a subject says how its types map to the spec's:
//   - a record, or a component's parameters, with `ASSAY_RECORD(Type, field, ...)`;
//   - an enum without values with `ASSAY_ENUM(Type, Variant, ...)`;
//   - each operation with `.op("name", &Class::method)`; its arguments come in the spec's
//     order, and their types come from the method's signature.
// A fallible operation returns its `Ok` value and throws `assay::Err(value)` for its `Err`.
// Anything else thrown is a `panic` reply, which fails the check with the message.
//
//     enum class PricingError { Expired };
//     ASSAY_ENUM(PricingError, Expired)
//     struct Binomial { std::uint32_t steps; double price(const OptionSpec&, const Market&) const; };
//     ASSAY_RECORD(Binomial, steps)
//
//     int main() {
//         assay::Subjects s;
//         s.component<Binomial>("Binomial").op("price", &Binomial::price);
//         return assay::serve(s);
//     }
//
// Whatever the subject writes to std::cout goes to stderr, so it can't break the protocol.

#pragma once

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <functional>
#include <iostream>
#include <map>
#include <memory>
#include <optional>
#include <set>
#include <sstream>
#include <stdexcept>
#include <string>
#include <tuple>
#include <type_traits>
#include <utility>
#include <vector>

namespace assay {

inline constexpr int protocol = 1;

// ---------------------------------------------------------------- JSON

/// A JSON value. A number keeps its text, so a 64-bit integer arrives exactly.
struct Json {
    enum class Kind { Null, Bool, Number, String, Array, Object };
    Kind kind = Kind::Null;
    bool boolean = false;
    std::string text;  // a number's digits, or a string's contents
    std::vector<Json> items;
    std::vector<std::pair<std::string, Json>> fields;  // in the order given

    static Json number(double v) {
        if (!std::isfinite(v)) {
            std::ostringstream m;
            m << "returned " << v << ", which JSON can't carry";
            throw std::domain_error(m.str());
        }
        char buf[32];
        std::snprintf(buf, sizeof buf, "%.17g", v);
        Json j;
        j.kind = Kind::Number;
        j.text = buf;
        return j;
    }
    static Json integer(long long v) {
        Json j;
        j.kind = Kind::Number;
        j.text = std::to_string(v);
        return j;
    }
    static Json unsigned_integer(unsigned long long v) {
        Json j;
        j.kind = Kind::Number;
        j.text = std::to_string(v);
        return j;
    }
    static Json string(std::string s) {
        Json j;
        j.kind = Kind::String;
        j.text = std::move(s);
        return j;
    }
    static Json array() {
        Json j;
        j.kind = Kind::Array;
        return j;
    }
    static Json object() {
        Json j;
        j.kind = Kind::Object;
        return j;
    }

    const Json& at(const std::string& name) const {
        for (const auto& [k, v] : fields)
            if (k == name) return v;
        throw std::out_of_range("no field `" + name + "`");
    }
};

namespace detail {

struct Parser {
    const std::string& s;
    std::size_t i = 0;

    [[noreturn]] void fail(const char* what) const {
        throw std::invalid_argument(std::string("invalid JSON: ") + what + " at " + std::to_string(i));
    }
    void ws() {
        while (i < s.size() && (s[i] == ' ' || s[i] == '\t' || s[i] == '\n' || s[i] == '\r')) ++i;
    }
    bool eat(char c) {
        ws();
        if (i < s.size() && s[i] == c) {
            ++i;
            return true;
        }
        return false;
    }
    void expect(const char* word) {
        for (const char* p = word; *p; ++p, ++i)
            if (i >= s.size() || s[i] != *p) fail("unexpected word");
    }
    std::string str() {
        if (!eat('"')) fail("expected a string");
        std::string out;
        while (i < s.size() && s[i] != '"') {
            char c = s[i++];
            if (c != '\\') {
                out += c;
                continue;
            }
            if (i >= s.size()) fail("bad escape");
            switch (char e = s[i++]) {
                case 'n': out += '\n'; break;
                case 't': out += '\t'; break;
                case 'r': out += '\r'; break;
                case 'b': out += '\b'; break;
                case 'f': out += '\f'; break;
                case 'u': {
                    unsigned cp = std::stoul(s.substr(i, 4), nullptr, 16);
                    i += 4;
                    if (cp >= 0xD800 && cp < 0xDC00 && s.compare(i, 2, "\\u") == 0) {
                        unsigned lo = std::stoul(s.substr(i + 2, 4), nullptr, 16);
                        i += 6;
                        cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                    }
                    if (cp < 0x80) out += char(cp);
                    else if (cp < 0x800) out += char(0xC0 | cp >> 6), out += char(0x80 | (cp & 0x3F));
                    else if (cp < 0x10000)
                        out += char(0xE0 | cp >> 12), out += char(0x80 | (cp >> 6 & 0x3F)), out += char(0x80 | (cp & 0x3F));
                    else
                        out += char(0xF0 | cp >> 18), out += char(0x80 | (cp >> 12 & 0x3F)),
                            out += char(0x80 | (cp >> 6 & 0x3F)), out += char(0x80 | (cp & 0x3F));
                    break;
                }
                default: out += e;
            }
        }
        if (i >= s.size()) fail("unterminated string");
        ++i;
        return out;
    }
    Json value() {
        ws();
        if (i >= s.size()) fail("unexpected end");
        char c = s[i];
        if (c == '{') {
            ++i;
            Json j = Json::object();
            if (eat('}')) return j;
            do {
                ws();
                std::string k = str();
                if (!eat(':')) fail("expected `:`");
                j.fields.emplace_back(std::move(k), value());
            } while (eat(','));
            if (!eat('}')) fail("expected `}`");
            return j;
        }
        if (c == '[') {
            ++i;
            Json j = Json::array();
            if (eat(']')) return j;
            do j.items.push_back(value());
            while (eat(','));
            if (!eat(']')) fail("expected `]`");
            return j;
        }
        if (c == '"') return Json::string(str());
        Json j;
        if (c == 't') expect("true"), j.kind = Json::Kind::Bool, j.boolean = true;
        else if (c == 'f') expect("false"), j.kind = Json::Kind::Bool;
        else if (c == 'n') expect("null");
        else {
            std::size_t start = i;
            while (i < s.size() && std::string("+-0123456789.eE").find(s[i]) != std::string::npos) ++i;
            if (start == i) fail("unexpected character");
            j.kind = Json::Kind::Number;
            j.text = s.substr(start, i - start);
        }
        return j;
    }
};

inline void write_string(std::string& out, const std::string& s) {
    out += '"';
    for (unsigned char c : s) {
        switch (c) {
            case '"': out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\n': out += "\\n"; break;
            case '\r': out += "\\r"; break;
            case '\t': out += "\\t"; break;
            default:
                if (c < 0x20) {
                    char buf[8];
                    std::snprintf(buf, sizeof buf, "\\u%04x", c);
                    out += buf;
                } else {
                    out += char(c);
                }
        }
    }
    out += '"';
}

}  // namespace detail

inline Json parse(const std::string& text) {
    detail::Parser p{text};
    Json j = p.value();
    p.ws();
    if (p.i != text.size()) p.fail("trailing characters");
    return j;
}

inline void write(std::string& out, const Json& j) {
    switch (j.kind) {
        case Json::Kind::Null: out += "null"; break;
        case Json::Kind::Bool: out += j.boolean ? "true" : "false"; break;
        case Json::Kind::Number: out += j.text; break;
        case Json::Kind::String: detail::write_string(out, j.text); break;
        case Json::Kind::Array:
            out += '[';
            for (std::size_t k = 0; k < j.items.size(); ++k) {
                if (k) out += ',';
                write(out, j.items[k]);
            }
            out += ']';
            break;
        case Json::Kind::Object:
            out += '{';
            for (std::size_t k = 0; k < j.fields.size(); ++k) {
                if (k) out += ',';
                detail::write_string(out, j.fields[k].first);
                out += ':';
                write(out, j.fields[k].second);
            }
            out += '}';
            break;
    }
}

inline std::string dump(const Json& j) {
    std::string out;
    write(out, j);
    return out;
}

// ---------------------------------------------------------------- values

/// `from_json(j, x)` and `to_json(x)`, found by argument-dependent lookup for the subject's
/// own types (`ASSAY_RECORD`, `ASSAY_ENUM`), and given here for the standard ones.
inline void from_json(const Json& j, bool& v) { v = j.boolean; }
inline void from_json(const Json& j, std::string& v) { v = j.text; }
inline Json to_json(bool v) {
    Json j;
    j.kind = Json::Kind::Bool;
    j.boolean = v;
    return j;
}
inline Json to_json(const std::string& v) { return Json::string(v); }
inline Json to_json(const char* v) { return Json::string(v); }

template <typename T>
std::enable_if_t<std::is_arithmetic_v<T> && !std::is_same_v<T, bool>> from_json(const Json& j, T& v) {
    if (j.kind != Json::Kind::Number) throw std::invalid_argument("expected a number");
    if constexpr (std::is_floating_point_v<T>) v = T(std::strtod(j.text.c_str(), nullptr));
    else if constexpr (std::is_signed_v<T>) v = T(std::strtoll(j.text.c_str(), nullptr, 10));
    else v = T(std::strtoull(j.text.c_str(), nullptr, 10));
}
template <typename T>
std::enable_if_t<std::is_arithmetic_v<T> && !std::is_same_v<T, bool>, Json> to_json(T v) {
    if constexpr (std::is_floating_point_v<T>) return Json::number(double(v));
    else if constexpr (std::is_signed_v<T>) return Json::integer(v);
    else return Json::unsigned_integer(v);
}

template <typename T>
void from_json(const Json& j, std::vector<T>& v) {
    v.clear();
    for (const auto& item : j.items) from_json(item, v.emplace_back());
}
template <typename T>
Json to_json(const std::vector<T>& v) {
    Json j = Json::array();
    for (const auto& item : v) j.items.push_back(to_json(item));
    return j;
}
template <typename T>
void from_json(const Json& j, std::set<T>& v) {
    v.clear();
    for (const auto& item : j.items) {
        T x;
        from_json(item, x);
        v.insert(std::move(x));
    }
}
template <typename T>
Json to_json(const std::set<T>& v) {
    Json j = Json::array();
    for (const auto& item : v) j.items.push_back(to_json(item));
    return j;
}
template <typename V>
void from_json(const Json& j, std::map<std::string, V>& v) {
    v.clear();
    for (const auto& [k, x] : j.fields) from_json(x, v[k]);
}
template <typename V>
Json to_json(const std::map<std::string, V>& v) {
    Json j = Json::object();
    for (const auto& [k, x] : v) j.fields.emplace_back(k, to_json(x));
    return j;
}
template <typename T>
void from_json(const Json& j, std::optional<T>& v) {
    if (j.kind == Json::Kind::Null) v.reset();
    else from_json(j, v.emplace());
}
template <typename T>
Json to_json(const std::optional<T>& v) {
    return v ? to_json(*v) : Json{};
}
template <typename... T>
void from_json(const Json& j, std::tuple<T...>& v) {
    std::size_t k = 0;
    std::apply([&](auto&... x) { (from_json(j.items.at(k++), x), ...); }, v);
}
template <typename... T>
Json to_json(const std::tuple<T...>& v) {
    Json j = Json::array();
    std::apply([&](const auto&... x) { (j.items.push_back(to_json(x)), ...); }, v);
    return j;
}

/// Thrown by a fallible operation to return the spec's `Err(value)`.
struct Err : std::exception {
    Json value;
    template <typename E>
    explicit Err(const E& e) : value(to_json(e)) {}
    const char* what() const noexcept override { return "Err"; }
};

// ---------------------------------------------------------------- components

class Subjects {
   public:
    using Op = std::function<Json(const Json& params, const std::vector<const Json*>& args)>;

    template <typename C>
    class Component {
       public:
        Component(Subjects& s, std::string name) : s_(s), name_(std::move(name)) {}

        /// Registers `method` as the operation `op`.
        template <typename R, typename... A>
        Component& op(const std::string& op, R (C::*method)(A...) const) {
            s_.ops_[{name_, op}] = [method](const Json& params, const std::vector<const Json*>& args) {
                C subject{};
                from_json(params, subject);
                return call<R, std::decay_t<A>...>(args, [&](auto&&... a) { return (subject.*method)(a...); });
            };
            return *this;
        }

       private:
        Subjects& s_;
        std::string name_;
    };

    /// Registers a component; its parameters are its fields (`ASSAY_RECORD`).
    template <typename C>
    Component<C> component(const std::string& name) {
        return Component<C>(*this, name);
    }

    /// Registers a sketch function.
    template <typename R, typename... A>
    Subjects& function(const std::string& name, R (*fn)(A...)) {
        ops_[{"", name}] = [fn](const Json&, const std::vector<const Json*>& args) {
            return call<R, std::decay_t<A>...>(args, [&](auto&&... a) { return fn(a...); });
        };
        return *this;
    }

    /// One request's reply.
    Json handle(const Json& request) const;

   private:
    template <typename R, typename... A, typename F>
    static Json call(const std::vector<const Json*>& args, F&& f) {
        if (args.size() != sizeof...(A)) {
            throw std::invalid_argument("takes " + std::to_string(sizeof...(A)) + " arguments, the request has " +
                                        std::to_string(args.size()));
        }
        std::tuple<A...> decoded;
        std::size_t k = 0;
        std::apply([&](auto&... x) { (from_json(*args[k++], x), ...); }, decoded);
        if constexpr (std::is_void_v<R>) {
            std::apply(f, decoded);
            return Json{};
        } else {
            return to_json(std::apply(f, decoded));
        }
    }

    std::map<std::pair<std::string, std::string>, Op> ops_;
};

inline Json reply(const char* key, Json value) {
    Json r = Json::object();
    r.fields.emplace_back(key, std::move(value));
    return r;
}

inline Json Subjects::handle(const Json& request) const {
    for (const auto& [k, v] : request.fields)
        if (k == "protocol") return reply("protocol", Json::integer(protocol));
    try {
        const std::string& component = request.at("component").text;
        const std::string& op = request.at("op").text;
        auto found = ops_.find({component, op});
        if (found == ops_.end()) {
            throw std::invalid_argument(component.empty() ? "the subject has no function `" + op + "`"
                                                          : "the subject has no operation `" + component + "." + op + "`");
        }
        static const Json none = Json::object();
        const Json* params = &none;
        std::vector<const Json*> args;
        for (const auto& [k, v] : request.fields) {
            if (k == "params") params = &v;
            if (k == "args")
                for (const auto& field : v.fields) args.push_back(&field.second);
        }
        return reply("ok", found->second(*params, args));
    } catch (const Err& e) {
        return reply("err", e.value);
    } catch (const std::exception& e) {
        return reply("panic", Json::string(e.what()));
    } catch (...) {
        return reply("panic", Json::string("threw something that isn't a std::exception"));
    }
}

/// Answers requests, one JSON line each, until stdin closes.
inline int serve(const Subjects& subjects) {
    std::streambuf* out = std::cout.rdbuf(std::cerr.rdbuf());
    std::ostream protocol_out(out);
    std::string line;
    while (std::getline(std::cin, line)) {
        if (line.find_first_not_of(" \t\r") == std::string::npos) continue;
        Json r;
        try {
            r = subjects.handle(parse(line));
        } catch (const std::exception& e) {
            r = reply("panic", Json::string(e.what()));
        }
        protocol_out << dump(r) << '\n' << std::flush;
    }
    std::cout.rdbuf(out);
    return 0;
}

}  // namespace assay

// ---------------------------------------------------------------- macros

#define ASSAY_DETAIL_EXPAND(x) x
#define ASSAY_DETAIL_GET(_1, _2, _3, _4, _5, _6, _7, _8, _9, _10, _11, _12, NAME, ...) NAME
#define ASSAY_DETAIL_FOR(F, ...)                                                                              \
    ASSAY_DETAIL_EXPAND(ASSAY_DETAIL_GET(__VA_ARGS__, ASSAY_DETAIL_F12, ASSAY_DETAIL_F11, ASSAY_DETAIL_F10,     \
                                         ASSAY_DETAIL_F9, ASSAY_DETAIL_F8, ASSAY_DETAIL_F7, ASSAY_DETAIL_F6,     \
                                         ASSAY_DETAIL_F5, ASSAY_DETAIL_F4, ASSAY_DETAIL_F3, ASSAY_DETAIL_F2,     \
                                         ASSAY_DETAIL_F1, unused)(F, __VA_ARGS__))
#define ASSAY_DETAIL_F1(F, a) F(a)
#define ASSAY_DETAIL_F2(F, a, ...) F(a) ASSAY_DETAIL_EXPAND(ASSAY_DETAIL_F1(F, __VA_ARGS__))
#define ASSAY_DETAIL_F3(F, a, ...) F(a) ASSAY_DETAIL_EXPAND(ASSAY_DETAIL_F2(F, __VA_ARGS__))
#define ASSAY_DETAIL_F4(F, a, ...) F(a) ASSAY_DETAIL_EXPAND(ASSAY_DETAIL_F3(F, __VA_ARGS__))
#define ASSAY_DETAIL_F5(F, a, ...) F(a) ASSAY_DETAIL_EXPAND(ASSAY_DETAIL_F4(F, __VA_ARGS__))
#define ASSAY_DETAIL_F6(F, a, ...) F(a) ASSAY_DETAIL_EXPAND(ASSAY_DETAIL_F5(F, __VA_ARGS__))
#define ASSAY_DETAIL_F7(F, a, ...) F(a) ASSAY_DETAIL_EXPAND(ASSAY_DETAIL_F6(F, __VA_ARGS__))
#define ASSAY_DETAIL_F8(F, a, ...) F(a) ASSAY_DETAIL_EXPAND(ASSAY_DETAIL_F7(F, __VA_ARGS__))
#define ASSAY_DETAIL_F9(F, a, ...) F(a) ASSAY_DETAIL_EXPAND(ASSAY_DETAIL_F8(F, __VA_ARGS__))
#define ASSAY_DETAIL_F10(F, a, ...) F(a) ASSAY_DETAIL_EXPAND(ASSAY_DETAIL_F9(F, __VA_ARGS__))
#define ASSAY_DETAIL_F11(F, a, ...) F(a) ASSAY_DETAIL_EXPAND(ASSAY_DETAIL_F10(F, __VA_ARGS__))
#define ASSAY_DETAIL_F12(F, a, ...) F(a) ASSAY_DETAIL_EXPAND(ASSAY_DETAIL_F11(F, __VA_ARGS__))

#define ASSAY_DETAIL_FROM(f) \
    for (const auto& [k_, v_] : j.fields)   \
        if (k_ == #f) from_json(v_, x.f);
#define ASSAY_DETAIL_TO(f) j.fields.emplace_back(#f, to_json(x.f));
#define ASSAY_DETAIL_NAME(v) {T::v, #v},

/// `from_json` and `to_json` for a struct, by field name. With no fields, use
/// `ASSAY_EMPTY(Type)`.
#define ASSAY_RECORD(Type, ...)                                                      \
    [[maybe_unused]] inline void from_json(const ::assay::Json& j, Type& x) {        \
        using ::assay::from_json;                                                    \
        ASSAY_DETAIL_FOR(ASSAY_DETAIL_FROM, __VA_ARGS__)                             \
    }                                                                                \
    [[maybe_unused]] inline ::assay::Json to_json(const Type& x) {                   \
        using ::assay::to_json;                                                      \
        ::assay::Json j = ::assay::Json::object();                                   \
        ASSAY_DETAIL_FOR(ASSAY_DETAIL_TO, __VA_ARGS__)                               \
        return j;                                                                    \
    }

#define ASSAY_EMPTY(Type)                                                                \
    [[maybe_unused]] inline void from_json(const ::assay::Json&, Type&) {}               \
    [[maybe_unused]] inline ::assay::Json to_json(const Type&) { return ::assay::Json::object(); }

/// `from_json` and `to_json` for an enum whose variants have no values, by name.
#define ASSAY_ENUM(Type, ...)                                                                   \
    [[maybe_unused]] inline const std::vector<std::pair<Type, const char*>>& assay_names(Type) { \
        using T = Type;                                                                         \
        static const std::vector<std::pair<Type, const char*>> names{                           \
            ASSAY_DETAIL_FOR(ASSAY_DETAIL_NAME, __VA_ARGS__)};                                  \
        return names;                                                                           \
    }                                                                                           \
    [[maybe_unused]] inline void from_json(const ::assay::Json& j, Type& x) {                   \
        for (const auto& [v, n] : assay_names(Type{}))                                          \
            if (j.text == n) {                                                                  \
                x = v;                                                                          \
                return;                                                                         \
            }                                                                                   \
        throw std::invalid_argument(#Type ": no variant `" + j.text + "`");                     \
    }                                                                                           \
    [[maybe_unused]] inline ::assay::Json to_json(Type x) {                                     \
        for (const auto& [v, n] : assay_names(Type{}))                                          \
            if (v == x) return ::assay::Json::string(n);                                        \
        throw std::invalid_argument(#Type ": a value with no name");                            \
    }
