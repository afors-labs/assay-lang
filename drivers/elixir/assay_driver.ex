defmodule AssayDriver do
  @moduledoc """
  The Elixir side of Assay's driver protocol (spec/bindings/driver.md). Elixir 1.18 or later
  (for `JSON`), no dependencies.

  A subject is ordinary Elixir: a struct module per component, whose fields are its
  parameters, and a function per operation in that module, taking the component first and
  then the spec's arguments in order. A fallible operation returns `{:ok, value}` or
  `{:error, reason}`; anything else it returns is the value.

      defmodule Binomial do
        defstruct [:steps]

        def price(%Binomial{steps: n}, %{expiry: t} = option, market) do
          if t <= 0, do: {:error, :expired}, else: {:ok, ...}
        end
      end

      AssayDriver.serve(%{"Binomial" => Binomial})

  Values arrive as JSON decodes them, with atom keys: a record is a map (`%{strike: 100.0}`),
  an enum variant its name as a string (`"Call"`). Going back, maps and structs become
  objects, and an atom names an enum variant: `:expired` and `:Expired` are both `"Expired"`.
  A sketch's functions live in the module given as `""`.

  Anything raised, thrown or exited is a `panic` reply, which fails the check with the
  message. (BEAM floats are always finite: arithmetic that would overflow raises instead.)
  """

  @protocol 1

  @doc "One request's reply, as a map."
  def handle(subjects, %{"protocol" => _}) when is_map(subjects), do: %{"protocol" => @protocol}

  def handle(subjects, %{"component" => component, "op" => op} = request) do
    args = request |> Map.get("args", %{}) |> ordered_values()
    module = Map.get(subjects, component)

    cond do
      module == nil and component == "" ->
        %{"panic" => "the subject has no function `#{op}`"}

      module == nil ->
        %{"panic" => "the subject has no component `#{component}`"}

      true ->
        fun = String.to_atom(op)
        params = atomize(Map.get(request, "params", %{}))
        call = if component == "", do: args, else: [struct!(module, params) | args]

        if function_exported?(module, fun, length(call)) do
          reply(apply(module, fun, call))
        else
          %{"panic" => "#{inspect(module)} has no function #{op}/#{length(call)}"}
        end
    end
  rescue
    e -> %{"panic" => Exception.message(e) <> where(__STACKTRACE__)}
  catch
    kind, value -> %{"panic" => "#{kind}: #{inspect(value)}"}
  end

  def handle(_, _), do: %{"panic" => "a request names no component and op"}

  defp reply({:ok, value}), do: %{"ok" => wire(value)}
  defp reply({:error, reason}), do: %{"err" => wire(reason)}
  defp reply(value), do: %{"ok" => wire(value)}

  defp where([{module, _, _, info} | _]) when module != __MODULE__ do
    case Keyword.fetch(info, :line) do
      {:ok, line} -> " (#{Path.basename(to_string(info[:file]))}:#{line})"
      :error -> ""
    end
  end

  defp where(_), do: ""

  # JSON objects keep their order on the wire, but Elixir maps don't: the request's arguments
  # are in the spec's order, so they're read from the raw text (see `serve/1`).
  defp ordered_values({:ordered, pairs}), do: Enum.map(pairs, fn {_, v} -> atomize(v) end)
  defp ordered_values(map) when is_map(map), do: map |> Map.values() |> Enum.map(&atomize/1)

  defp atomize(map) when is_map(map), do: Map.new(map, fn {k, v} -> {String.to_atom(k), atomize(v)} end)
  defp atomize(list) when is_list(list), do: Enum.map(list, &atomize/1)
  defp atomize(v), do: v

  @doc "A value as the protocol writes it."
  def wire(nil), do: nil
  def wire(b) when is_boolean(b), do: b
  def wire(a) when is_atom(a), do: a |> Atom.to_string() |> Macro.camelize()

  def wire(%Date{} = d), do: Date.to_iso8601(d)
  def wire(%MapSet{} = s), do: s |> MapSet.to_list() |> wire()
  def wire(%_{} = s), do: s |> Map.from_struct() |> wire()
  def wire(m) when is_map(m), do: Map.new(m, fn {k, v} -> {to_string(k), wire(v)} end)
  def wire(t) when is_tuple(t), do: t |> Tuple.to_list() |> wire()
  def wire(l) when is_list(l), do: Enum.map(l, &wire/1)
  def wire(v), do: v

  @doc """
  Answers requests, one JSON line each, until stdin closes. `subjects` maps a component's
  name to its module, and `""` to the module holding a sketch's functions.
  """
  def serve(subjects) do
    # Whatever the subject prints goes to stderr, so it can't break the protocol.
    out = Process.group_leader()
    Process.group_leader(self(), Process.whereis(:standard_error))
    loop(subjects, out)
  end

  defp loop(subjects, out) do
    case IO.read(out, :line) do
      :eof ->
        :ok

      {:error, _} ->
        :ok

      line ->
        line = String.trim(line)

        unless line == "" do
          reply =
            case JSON.decode(line) do
              {:ok, request} -> handle(subjects, keep_arg_order(request, line))
              {:error, e} -> %{"panic" => "invalid JSON request: #{inspect(e)}"}
            end

          text =
            try do
              JSON.encode!(reply)
            rescue
              e -> JSON.encode!(%{"panic" => Exception.message(e)})
            end

          IO.write(out, text <> "\n")
        end

        loop(subjects, out)
    end
  end

  # The argument names in the order the request's text gives them.
  defp keep_arg_order(%{"args" => args} = request, line) when map_size(args) > 1 do
    {start, _} = :binary.match(line, ~s("args":))
    from = fn n -> :binary.match(line, ~s("#{n}":), scope: {start, byte_size(line) - start}) |> elem(0) end
    order = args |> Map.keys() |> Enum.sort_by(from)
    %{request | "args" => {:ordered, Enum.map(order, &{&1, args[&1]})}}
  end

  defp keep_arg_order(request, _), do: request
end
