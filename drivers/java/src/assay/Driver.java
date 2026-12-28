package assay;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.PrintStream;
import java.lang.reflect.Constructor;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.lang.reflect.ParameterizedType;
import java.lang.reflect.RecordComponent;
import java.lang.reflect.Type;
import java.math.BigDecimal;
import java.math.BigInteger;
import java.nio.charset.StandardCharsets;
import java.time.LocalDate;
import java.util.ArrayList;
import java.util.Collection;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.Set;

/**
 * The Java side of Assay's driver protocol (spec/bindings/driver.md). Java 17 or later, no
 * dependencies.
 *
 * <p>A subject is ordinary Java: records for records, enums for enums without values, and a
 * class per component, best a record whose components are its parameters (a class with a
 * constructor taking them in the spec's order also works). An operation is a public method of
 * the same name; its arguments come in the spec's order and decode by its parameter types,
 * generics included. A fallible operation returns its {@code Ok} value and throws
 * {@code new Err(value)} for its {@code Err}.
 *
 * <pre>{@code
 * record Binomial(int steps) implements Pricer {
 *     public double price(OptionSpec option, Market market) {
 *         if (option.expiry() <= 0) throw new Err(PricingError.Expired);
 *         ...
 *     }
 * }
 *
 * public static void main(String[] args) {
 *     Driver.serve(Map.of("Binomial", Binomial.class));
 * }
 * }</pre>
 *
 * <p>Anything else thrown is a {@code panic} reply, which fails the check with the message.
 * Whatever the subject prints to {@code System.out} goes to stderr, so it can't break the
 * protocol.
 */
public final class Driver {
    public static final int PROTOCOL = 1;

    private Driver() {}

    /** Thrown by a fallible operation to return the spec's {@code Err(value)}. */
    public static final class Err extends RuntimeException {
        private static final long serialVersionUID = 1L;
        private final transient Object value;

        public Err(Object value) {
            super("Err(" + value + ")", null, false, false);
            this.value = value;
        }

        public Object value() {
            return value;
        }
    }

    // ------------------------------------------------------------ JSON

    /** A parsed JSON value: null, Boolean, String, BigDecimal, List or LinkedHashMap. */
    static Object parse(String s) {
        var p = new Parser(s);
        Object v = p.value();
        p.ws();
        if (p.i != s.length()) throw new IllegalArgumentException("invalid JSON: trailing characters");
        return v;
    }

    private static final class Parser {
        final String s;
        int i;

        Parser(String s) {
            this.s = s;
        }

        void ws() {
            while (i < s.length() && Character.isWhitespace(s.charAt(i))) i++;
        }

        boolean eat(char c) {
            ws();
            if (i < s.length() && s.charAt(i) == c) {
                i++;
                return true;
            }
            return false;
        }

        IllegalArgumentException fail(String what) {
            return new IllegalArgumentException("invalid JSON: " + what + " at " + i);
        }

        Object value() {
            ws();
            if (i >= s.length()) throw fail("unexpected end");
            char c = s.charAt(i);
            if (c == '{') {
                i++;
                var m = new LinkedHashMap<String, Object>();
                if (eat('}')) return m;
                do {
                    ws();
                    String k = string();
                    if (!eat(':')) throw fail("expected ':'");
                    m.put(k, value());
                } while (eat(','));
                if (!eat('}')) throw fail("expected '}'");
                return m;
            }
            if (c == '[') {
                i++;
                var l = new ArrayList<Object>();
                if (eat(']')) return l;
                do l.add(value());
                while (eat(','));
                if (!eat(']')) throw fail("expected ']'");
                return l;
            }
            if (c == '"') return string();
            if (s.startsWith("true", i)) {
                i += 4;
                return Boolean.TRUE;
            }
            if (s.startsWith("false", i)) {
                i += 5;
                return Boolean.FALSE;
            }
            if (s.startsWith("null", i)) {
                i += 4;
                return null;
            }
            int start = i;
            while (i < s.length() && "+-0123456789.eE".indexOf(s.charAt(i)) >= 0) i++;
            if (start == i) throw fail("unexpected character");
            return new BigDecimal(s.substring(start, i));
        }

        String string() {
            if (s.charAt(i) != '"') throw fail("expected a string");
            i++;
            var b = new StringBuilder();
            while (i < s.length() && s.charAt(i) != '"') {
                char c = s.charAt(i++);
                if (c != '\\') {
                    b.append(c);
                    continue;
                }
                char e = s.charAt(i++);
                switch (e) {
                    case 'n' -> b.append('\n');
                    case 't' -> b.append('\t');
                    case 'r' -> b.append('\r');
                    case 'b' -> b.append('\b');
                    case 'f' -> b.append('\f');
                    case 'u' -> {
                        b.append((char) Integer.parseInt(s.substring(i, i + 4), 16));
                        i += 4;
                    }
                    default -> b.append(e);
                }
            }
            if (i >= s.length()) throw fail("unterminated string");
            i++;
            return b.toString();
        }
    }

    static void write(StringBuilder out, Object v) {
        if (v == null) {
            out.append("null");
        } else if (v instanceof Boolean || v instanceof Integer || v instanceof Long || v instanceof Short
                || v instanceof Byte || v instanceof BigInteger) {
            out.append(v);
        } else if (v instanceof Double || v instanceof Float) {
            double d = ((Number) v).doubleValue();
            if (!Double.isFinite(d)) throw new ArithmeticException("returned " + d + ", which JSON can't carry");
            out.append(d);
        } else if (v instanceof BigDecimal d) {
            out.append('"').append(d.toPlainString()).append('"');
        } else if (v instanceof CharSequence || v instanceof LocalDate) {
            quote(out, v.toString());
        } else if (v instanceof Enum<?> e) {
            quote(out, e.name());
        } else if (v instanceof Optional<?> o) {
            write(out, o.orElse(null));
        } else if (v instanceof Collection<?> c) {
            out.append('[');
            boolean first = true;
            for (Object x : c) {
                if (!first) out.append(',');
                first = false;
                write(out, x);
            }
            out.append(']');
        } else if (v instanceof Map<?, ?> m) {
            out.append('{');
            boolean first = true;
            for (var e : m.entrySet()) {
                if (!first) out.append(',');
                first = false;
                quote(out, String.valueOf(e.getKey() instanceof Enum<?> k ? k.name() : e.getKey()));
                out.append(':');
                write(out, e.getValue());
            }
            out.append('}');
        } else if (v.getClass().isRecord()) {
            out.append('{');
            boolean first = true;
            for (RecordComponent rc : v.getClass().getRecordComponents()) {
                if (!first) out.append(',');
                first = false;
                quote(out, rc.getName());
                out.append(':');
                try {
                    rc.getAccessor().setAccessible(true);
                    write(out, rc.getAccessor().invoke(v));
                } catch (ReflectiveOperationException e) {
                    throw new IllegalStateException(e);
                }
            }
            out.append('}');
        } else {
            throw new IllegalArgumentException("can't send a " + v.getClass().getName());
        }
    }

    private static void quote(StringBuilder out, String s) {
        out.append('"');
        for (int k = 0; k < s.length(); k++) {
            char c = s.charAt(k);
            switch (c) {
                case '"' -> out.append("\\\"");
                case '\\' -> out.append("\\\\");
                case '\n' -> out.append("\\n");
                case '\r' -> out.append("\\r");
                case '\t' -> out.append("\\t");
                default -> {
                    if (c < 0x20) out.append(String.format("\\u%04x", (int) c));
                    else out.append(c);
                }
            }
        }
        out.append('"');
    }

    // ------------------------------------------------------------ values

    /** A parsed JSON value as the Java type {@code t}. */
    @SuppressWarnings({"unchecked", "rawtypes"})
    static Object decode(Object v, Type t) {
        Class<?> raw = t instanceof ParameterizedType p ? (Class<?>) p.getRawType() : (Class<?>) t;
        Type[] params = t instanceof ParameterizedType p ? p.getActualTypeArguments() : new Type[0];
        if (raw == Optional.class) return v == null ? Optional.empty() : Optional.of(decode(v, params[0]));
        if (v == null) {
            if (raw.isPrimitive()) throw new IllegalArgumentException("null for a " + raw.getName());
            return null;
        }
        if (raw == double.class || raw == Double.class) return ((BigDecimal) v).doubleValue();
        if (raw == float.class || raw == Float.class) return ((BigDecimal) v).floatValue();
        if (raw == long.class || raw == Long.class) return unsignedLong((BigDecimal) v);
        if (raw == int.class || raw == Integer.class) return ((BigDecimal) v).intValueExact();
        if (raw == short.class || raw == Short.class) return ((BigDecimal) v).shortValueExact();
        if (raw == byte.class || raw == Byte.class) return ((BigDecimal) v).byteValueExact();
        if (raw == BigInteger.class) return ((BigDecimal) v).toBigIntegerExact();
        if (raw == boolean.class || raw == Boolean.class) return v;
        if (raw == String.class) return v;
        if (raw == BigDecimal.class) return new BigDecimal((String) v);
        if (raw == LocalDate.class) return LocalDate.parse((String) v);
        if (raw.isEnum()) {
            if (!(v instanceof String name)) {
                throw new IllegalArgumentException(raw.getSimpleName() + ": a variant with values has no enum mapping");
            }
            return Enum.valueOf((Class<Enum>) raw, name);
        }
        if (List.class.isAssignableFrom(raw) || raw == Collection.class) {
            var out = new ArrayList<Object>();
            for (Object x : (List<?>) v) out.add(decode(x, params.length > 0 ? params[0] : Object.class));
            return out;
        }
        if (Set.class.isAssignableFrom(raw)) {
            var out = new LinkedHashSet<Object>();
            for (Object x : (List<?>) v) out.add(decode(x, params.length > 0 ? params[0] : Object.class));
            return out;
        }
        if (Map.class.isAssignableFrom(raw)) {
            var out = new LinkedHashMap<Object, Object>();
            for (var e : ((Map<String, Object>) v).entrySet()) {
                out.put(decode(mapKey(e.getKey(), params[0]), params[0]),
                        decode(e.getValue(), params[1]));
            }
            return out;
        }
        if (raw.isRecord()) {
            var fields = (Map<String, Object>) v;
            RecordComponent[] rcs = raw.getRecordComponents();
            Object[] values = new Object[rcs.length];
            Class<?>[] types = new Class<?>[rcs.length];
            for (int k = 0; k < rcs.length; k++) {
                values[k] = decode(fields.get(rcs[k].getName()), rcs[k].getGenericType());
                types[k] = rcs[k].getType();
            }
            return construct(raw, types, values);
        }
        if (raw == Object.class) return v;
        throw new IllegalArgumentException("can't decode a " + raw.getName());
    }

    /** A map key, which JSON always writes as a string, as the key type wants it. */
    private static Object mapKey(String key, Type t) {
        Class<?> raw = t instanceof Class<?> c ? c : Object.class;
        boolean numeric = Number.class.isAssignableFrom(raw) || (raw.isPrimitive() && raw != boolean.class);
        return numeric ? new BigDecimal(key) : key;
    }

    /** A u64 above Long.MAX_VALUE wraps, as Java's unsigned long arithmetic expects. */
    private static long unsignedLong(BigDecimal v) {
        BigInteger b = v.toBigIntegerExact();
        if (b.bitLength() > 64 || b.signum() < 0 && b.bitLength() > 63) {
            throw new ArithmeticException(b + " doesn't fit in 64 bits");
        }
        return b.longValue();
    }

    private static Object construct(Class<?> c, Class<?>[] types, Object[] values) {
        try {
            Constructor<?> k = c.getDeclaredConstructor(types);
            k.setAccessible(true);
            return k.newInstance(values);
        } catch (InvocationTargetException e) {
            throw sneaky(e.getCause());
        } catch (ReflectiveOperationException e) {
            throw new IllegalArgumentException("can't build a " + c.getSimpleName() + ": " + e);
        }
    }

    @SuppressWarnings("unchecked")
    private static <T extends Throwable> RuntimeException sneaky(Throwable t) throws T {
        throw (T) t;
    }

    // ------------------------------------------------------------ requests

    /** A component built from the request's parameters, by name for a record. */
    @SuppressWarnings("unchecked")
    private static Object build(Class<?> c, Map<String, Object> params) {
        if (c.isRecord()) return decode(params, c);
        for (Constructor<?> k : c.getDeclaredConstructors()) {
            if (k.getParameterCount() != params.size()) continue;
            Type[] types = k.getGenericParameterTypes();
            Object[] values = new Object[types.length];
            int n = 0;
            for (Object v : params.values()) values[n] = decode(v, types[n++]);
            return construct(c, k.getParameterTypes(), values);
        }
        throw new IllegalArgumentException(c.getSimpleName() + " has no constructor taking " + params.size() + " parameters");
    }

    private static Method method(Class<?> c, String op, int arity) {
        for (Method m : c.getMethods()) {
            if (m.getName().equals(op) && m.getParameterCount() == arity) return m;
        }
        throw new IllegalArgumentException(c.getSimpleName() + " has no public method `" + op + "` taking " + arity + " arguments");
    }

    /** One request's reply. {@code subjects} maps a component's name to its class, and a
     *  sketch function's name to the class holding a static method of that name. */
    @SuppressWarnings("unchecked")
    public static Map<String, Object> handle(Map<String, Class<?>> subjects, Map<String, Object> request) {
        if (request.containsKey("protocol")) return Map.of("protocol", PROTOCOL);
        try {
            String component = (String) request.get("component");
            String op = (String) request.get("op");
            var params = (Map<String, Object>) request.getOrDefault("params", Map.of());
            var args = new ArrayList<>(((Map<String, Object>) request.getOrDefault("args", Map.of())).values());
            Class<?> c = subjects.get(component.isEmpty() ? op : component);
            if (c == null) {
                throw new IllegalArgumentException(component.isEmpty()
                        ? "the subject has no function `" + op + "`"
                        : "the subject has no component `" + component + "`");
            }
            Method m = method(c, op, args.size());
            Object target = Modifier.isStatic(m.getModifiers()) ? null : build(c, params);
            Type[] types = m.getGenericParameterTypes();
            Object[] values = new Object[types.length];
            for (int k = 0; k < types.length; k++) values[k] = decode(args.get(k), types[k]);
            Object result;
            try {
                m.setAccessible(true);
                result = m.invoke(target, values);
            } catch (InvocationTargetException e) {
                throw e.getCause();
            }
            var reply = new LinkedHashMap<String, Object>();
            reply.put("ok", result);
            return reply;
        } catch (Err e) {
            var reply = new LinkedHashMap<String, Object>();
            reply.put("err", e.value());
            return reply;
        } catch (Throwable e) {
            return Map.of("panic", describe(e));
        }
    }

    private static String describe(Throwable e) {
        // Where it was thrown, if that was in the subject's code rather than the driver's.
        String where = "";
        for (StackTraceElement f : e.getStackTrace()) {
            String c = f.getClassName();
            if (c.startsWith("java.") || c.startsWith("jdk.")) continue;
            if (!c.startsWith("assay.Driver")) where = " (" + f.getFileName() + ":" + f.getLineNumber() + ")";
            break;
        }
        return e.getClass().getSimpleName() + ": " + e.getMessage() + where;
    }

    /** The reply as one JSON line; a value JSON can't carry is a panic. */
    static String reply(Map<String, Object> reply) {
        var out = new StringBuilder();
        try {
            write(out, reply);
        } catch (RuntimeException e) {
            out.setLength(0);
            write(out, Map.of("panic", e.getMessage()));
        }
        return out.toString();
    }

    /** Answers requests, one JSON line each, until stdin closes. */
    @SuppressWarnings("unchecked")
    public static void serve(Map<String, Class<?>> subjects) throws java.io.IOException {
        PrintStream out = new PrintStream(new java.io.FileOutputStream(java.io.FileDescriptor.out), false, StandardCharsets.UTF_8);
        System.setOut(System.err);
        var in = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
        String line;
        while ((line = in.readLine()) != null) {
            if (line.isBlank()) continue;
            Map<String, Object> r;
            try {
                r = handle(subjects, (Map<String, Object>) parse(line));
            } catch (RuntimeException e) {
                r = Map.of("panic", "invalid JSON request: " + e.getMessage());
            }
            out.print(reply(r));
            out.print('\n');
            out.flush();
        }
    }
}
