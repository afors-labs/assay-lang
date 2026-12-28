; Assay highlights. Capture names follow the common tree-sitter set (Neovim, Helix, Zed).
; Later patterns win in Neovim and earlier ones in Helix, so no two of these overlap.

(comment) @comment
((comment) @comment.documentation
  (#match? @comment.documentation "^///"))

[
  "package" "use" "unit" "type" "record" "enum" "interface" "external" "component"
  "subsystem" "store" "frame" "surface" "view" "machine" "invariants" "laws" "formula"
  "rules" "budgets" "sketch" "bind" "open" "free" "fn" "async" "provides" "uses" "param"
  "effects" "let" "for" "in" "is" "where" "given" "with" "under" "tol" "except" "because"
  "then"
] @keyword

"none" @constant.builtin
(boolean) @boolean
(number) @number
(number_with_unit) @number
(string) @string
(wildcard) @variable.builtin

; ---- declarations ----
(package_declaration name: (path (identifier) @module))
(use_declaration (identifier) @module)
(use_item (identifier) @module)
(subsystem_declaration name: (identifier) @module)
(subsystem_declaration (path (identifier) @type))

(unit_declaration name: (identifier) @type)
(type_declaration name: (identifier) @type)
(record_declaration name: (identifier) @type)
(enum_declaration name: (identifier) @type)
(interface_declaration name: (identifier) @type)
(external_declaration name: (identifier) @type)
(component_declaration name: (identifier) @type)
(view_declaration name: (identifier) @type)
(surface_declaration name: (identifier) @type)
(frame_declaration name: (identifier) @type)
(machine_declaration name: (identifier) @type)
(store_declaration name: (identifier) @variable)
(store_declaration kind: (identifier) @type.builtin)

(variant name: (identifier) @constant)
(transition (identifier) @constant)
(field_declaration name: (identifier) @property)
(parameter name: (identifier) @variable.parameter)
(param_declaration name: (identifier) @variable.parameter)
(function_signature name: (identifier) @function)
(provides (path (identifier) @type))
(uses (path (identifier) @type))
(effect (identifier) @constant.builtin)

(type_reference name: (path (identifier) @type))
(attribute "@" @attribute name: (identifier) @attribute)

; ---- checked clauses ----
(entry name: (identifier) @variable)
(generated_binder name: (identifier) @variable.parameter)
(data_binder name: (identifier) @variable.parameter)
(forall_expression name: (identifier) @variable.parameter)
(let_statement name: (identifier) @variable)
(formula_block component: (path (identifier) @type) operation: (identifier) @function)
(given target: (target (identifier) @variable))
(glob (path (identifier) @type))

; ---- bindings ----
(bind_declaration name: (path (identifier) @module) language: (identifier) @function.builtin)
(bind_entry name: (identifier) @property kind: (identifier) @function.builtin)

; ---- expressions ----
(call_expression function: (path (identifier) @function.call))
(call_expression function: (field_expression field: (identifier) @function.method.call))
(field_expression field: (identifier) @property)
(row_field (identifier) @property)
(named_argument name: (identifier) @variable.parameter)
(field_init name: (identifier) @property)
(record_literal type: (path (identifier) @type))

[
  "==" "!=" "<=" ">=" "<" ">" "+" "-" "*" "/" "%" "^" "!" "&&" "||" "=>" ".." "..=" "->" "=" "|"
] @operator

["(" ")" "{" "}" "[" "]"] @punctuation.bracket
["," ":" "::" "."] @punctuation.delimiter
