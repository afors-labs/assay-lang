"""
The Julia side of Assay's driver protocol (spec/bindings/driver.md). Julia 1.9 or later, no
packages.

A subject is ordinary Julia, in a module: a struct for each record, `@enum` for each enum
without values, a struct per component whose fields are its parameters, and a function per
operation that takes the component first, then the spec's arguments in order, so multiple
dispatch picks the implementation:

    struct Binomial <: Pricer
        steps::Int
    end

    function price(p::Binomial, option::OptionSpec, market::Market)
        option.expiry <= 0 && throw(Err(Expired))
        ...
    end

    AssayDriver.serve(Pricing)

A sketch's function takes just the arguments. The method's argument types say how to decode
them. A fallible operation returns its `Ok` value and throws `Err(value)` for its `Err`.
Anything else thrown is a `panic` reply, which fails the check with the message.
"""
module AssayDriver

using Dates

export Err, serve

const PROTOCOL = 1

"Thrown by a fallible operation to return the spec's `Err(value)`."
struct Err <: Exception
    value::Any
end

# ---------------------------------------------------------------- JSON

"A JSON number, kept as its text so a 64-bit integer arrives exactly."
struct Num
    text::String
end

mutable struct Parser
    s::String
    i::Int
end

ws!(p) = while p.i <= ncodeunits(p.s) && p.s[p.i] in (' ', '\t', '\n', '\r'); p.i += 1; end
peek(p) = (ws!(p); p.i <= ncodeunits(p.s) ? p.s[p.i] : '\0')
function eat!(p, c)
    peek(p) == c || return false
    p.i += 1
    true
end
fail(p, what) = throw(ArgumentError("invalid JSON: $what at $(p.i)"))

function value!(p::Parser)
    c = peek(p)
    if c == '{'
        p.i += 1
        d = Pair{String,Any}[]
        eat!(p, '}') && return d
        while true
            ws!(p)
            k = string!(p)
            eat!(p, ':') || fail(p, "expected ':'")
            push!(d, k => value!(p))
            eat!(p, ',') || break
        end
        eat!(p, '}') || fail(p, "expected '}'")
        return d
    elseif c == '['
        p.i += 1
        a = Any[]
        eat!(p, ']') && return a
        while true
            push!(a, value!(p))
            eat!(p, ',') || break
        end
        eat!(p, ']') || fail(p, "expected ']'")
        return a
    elseif c == '"'
        return string!(p)
    end
    for (word, v) in (("true", true), ("false", false), ("null", nothing))
        if startswith(SubString(p.s, p.i), word)
            p.i += length(word)
            return v
        end
    end
    start = p.i
    while p.i <= ncodeunits(p.s) && p.s[p.i] in "+-0123456789.eE"
        p.i += 1
    end
    start == p.i && fail(p, "unexpected character")
    Num(p.s[start:p.i-1])
end

function string!(p::Parser)
    p.s[p.i] == '"' || fail(p, "expected a string")
    p.i += 1
    io = IOBuffer()
    while p.i <= ncodeunits(p.s) && p.s[p.i] != '"'
        c = p.s[p.i]
        p.i = nextind(p.s, p.i)
        if c != '\\'
            print(io, c)
            continue
        end
        e = p.s[p.i]
        p.i += 1
        if e == 'u'
            cp = parse(UInt32, p.s[p.i:p.i+3]; base = 16)
            p.i += 4
            if 0xD800 <= cp < 0xDC00 && startswith(SubString(p.s, p.i), "\\u")
                lo = parse(UInt32, p.s[p.i+2:p.i+5]; base = 16)
                p.i += 6
                cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00)
            end
            print(io, Char(cp))
        else
            print(io, get(Dict('n' => '\n', 't' => '\t', 'r' => '\r', 'b' => '\b', 'f' => '\f'), e, e))
        end
    end
    p.i > ncodeunits(p.s) && fail(p, "unterminated string")
    p.i += 1
    String(take!(io))
end

"Parses one JSON text; objects are vectors of pairs, in order."
function parse_json(s::AbstractString)
    p = Parser(String(s), 1)
    v = value!(p)
    ws!(p)
    p.i <= ncodeunits(p.s) && fail(p, "trailing characters")
    v
end

field(d::Vector{Pair{String,Any}}, k, default = nothing) =
    (i = findfirst(x -> x.first == k, d); i === nothing ? default : d[i].second)

function write_json(io::IO, v)
    if v === nothing
        print(io, "null")
    elseif v isa Bool
        print(io, v)
    elseif v isa Integer
        print(io, v)
    elseif v isa AbstractFloat
        isfinite(v) || throw(DomainError(v, "returned $v, which JSON can't carry"))
        print(io, repr(Float64(v)))
    elseif v isa AbstractString || v isa Symbol
        write_string(io, string(v))
    elseif v isa Date
        write_string(io, Dates.format(v, "yyyy-mm-dd"))
    elseif v isa Enum
        write_string(io, string(Symbol(v)))
    elseif v isa Vector{Pair{String,Any}}
        print(io, '{')
        for (k, (name, x)) in enumerate(v)
            k > 1 && print(io, ',')
            write_string(io, name)
            print(io, ':')
            write_json(io, x)
        end
        print(io, '}')
    elseif v isa AbstractDict
        write_json(io, Pair{String,Any}[string(k isa Enum ? Symbol(k) : k) => x for (k, x) in v])
    elseif v isa Union{AbstractVector,AbstractSet,Tuple}
        print(io, '[')
        for (k, x) in enumerate(v)
            k > 1 && print(io, ',')
            write_json(io, x)
        end
        print(io, ']')
    elseif isstructtype(typeof(v))
        write_json(io, Pair{String,Any}[string(f) => getfield(v, f) for f in fieldnames(typeof(v))])
    else
        throw(ArgumentError("can't send a $(typeof(v))"))
    end
end

function write_string(io::IO, s::AbstractString)
    print(io, '"')
    for c in s
        if c == '"'
            print(io, "\\\"")
        elseif c == '\\'
            print(io, "\\\\")
        elseif c == '\n'
            print(io, "\\n")
        elseif c < ' '
            print(io, "\\u", string(UInt32(c); base = 16, pad = 4))
        else
            print(io, c)
        end
    end
    print(io, '"')
end

# ---------------------------------------------------------------- values

"A parsed JSON value as the Julia type `T`."
function decode(v, ::Type{T}) where {T}
    if T === Any
        return v isa Num ? Base.parse(Float64, v.text) : v
    elseif v === nothing
        Nothing <: T && return nothing
        throw(ArgumentError("null for a $T"))
    elseif T isa Union
        return decode(v, Base.typesplit(T, Nothing))
    elseif T <: Integer
        return Base.parse(T, v.text)
    elseif T <: AbstractFloat
        return Base.parse(T, v.text)
    elseif T <: Bool || T <: AbstractString
        return T(v)
    elseif T <: Date
        return Date(v)
    elseif T <: Enum
        v isa String || throw(ArgumentError("$T: a variant with values has no enum mapping"))
        for x in instances(T)
            Symbol(x) === Symbol(v) && return x
        end
        throw(ArgumentError("$T: no variant `$v`"))
    elseif T <: AbstractVector
        return eltype(T)[decode(x, eltype(T)) for x in v]
    elseif T <: AbstractSet
        return T(decode(x, eltype(T)) for x in v)
    elseif T <: Tuple
        return Tuple(decode(x, t) for (x, t) in zip(v, fieldtypes(T)))
    elseif T <: AbstractDict
        K, V = keytype(T), valtype(T)
        return T(decode(K <: Number ? Num(k) : k, K) => decode(x, V) for (k, x) in v)
    elseif isstructtype(T)
        return T((decode(field(v, string(f)), t) for (f, t) in zip(fieldnames(T), fieldtypes(T)))...)
    end
    throw(ArgumentError("can't decode a $T"))
end

# ---------------------------------------------------------------- requests

"The method of `f` for `n` arguments after `first` (a component, or nothing for a sketch)."
function find_method(f, first, n)
    for m in methods(f)
        sig = Base.unwrap_unionall(m.sig).parameters[2:end]
        if first === nothing
            length(sig) == n && return sig
        elseif length(sig) == n + 1 && first isa sig[1]
            return sig[2:end]
        end
    end
    nothing
end

"One request's reply, as pairs in order."
function handle(mod::Module, request)
    if field(request, "protocol") !== nothing
        return Pair{String,Any}["protocol" => PROTOCOL]
    end
    try
        component = field(request, "component")
        op = field(request, "op")
        args = [x.second for x in field(request, "args", Pair{String,Any}[])]
        isdefined(mod, Symbol(op)) || throw(ArgumentError("the subject has no function `$op`"))
        f = getfield(mod, Symbol(op))
        subject = nothing
        if !isempty(component)
            isdefined(mod, Symbol(component)) || throw(ArgumentError("the subject has no component `$component`"))
            subject = decode(field(request, "params", Pair{String,Any}[]), getfield(mod, Symbol(component)))
        end
        types = find_method(f, subject, length(args))
        types === nothing &&
            throw(ArgumentError("`$op` has no method for $(subject === nothing ? "" : "$(typeof(subject)) and ")$(length(args)) arguments"))
        values = [decode(x, t) for (x, t) in zip(args, types)]
        result = subject === nothing ? Base.invokelatest(f, values...) : Base.invokelatest(f, subject, values...)
        Pair{String,Any}["ok" => result]
    catch e
        e isa Err && return Pair{String,Any}["err" => e.value]
        Pair{String,Any}["panic" => describe(e, catch_backtrace())]
    end
end

function describe(e, bt)
    msg = sprint(showerror, e)
    for frame in stacktrace(bt)
        file = string(frame.file)
        (frame.func in (:handle, :decode, :find_method) || startswith(file, ".") || occursin("/julia/", file)) && continue
        endswith(file, "AssayDriver.jl") && break
        return "$msg ($(basename(file)):$(frame.line))"
    end
    msg
end

"Answers requests, one JSON line each, until stdin closes. `mod` holds the subject's
components and functions."
function serve(mod::Module; input::IO = stdin, output::IO = stdout)
    # Whatever the subject prints goes to stderr, so it can't break the protocol.
    redirect_stdout(stderr) do
        for line in eachline(input)
            isempty(strip(line)) && continue
            reply = try
                handle(mod, parse_json(line))
            catch e
                Pair{String,Any}["panic" => "invalid JSON request: " * sprint(showerror, e)]
            end
            text = try
                sprint(write_json, reply)
            catch e
                sprint(write_json, Pair{String,Any}["panic" => sprint(showerror, e)])
            end
            write(output, text, '\n')
            flush(output)
        end
    end
end

end
