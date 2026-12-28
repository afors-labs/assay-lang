/**
 * Tree-sitter grammar for Assay (v0.3), for editors other than VS Code and for GitHub.
 *
 * A port of the executable grammar (an LALR(1) Lark file kept beside spec/grammar.ebnf, which
 * is normative). Assay is free form: line breaks never matter and nothing separates clauses,
 * because every member and clause starts with a keyword or `name:`. The expression rules are
 * layered as in the EBNF rather than one precedence table, so the grammar needs no declared
 * conflicts. Three families share them:
 *   - full expressions (`let`, arguments, brackets);
 *   - an entry's body, where a `where` at the outer level is the entry's, not a filter;
 *   - conditions in clause heads (`where`, `given`, `tol`, `under`), where a record literal
 *     would swallow the block's `{`, so it needs brackets.
 * It accepts every spec in the repository and the trials, and rejects every reject case of the
 * executable grammar. The checker (`assay check`) remains the authority on what a spec means.
 */

const KEYWORDS = [
  'package', 'use', 'unit', 'type', 'record', 'enum', 'interface', 'external', 'component',
  'subsystem', 'store', 'frame', 'surface', 'view', 'machine', 'invariants', 'laws', 'formula',
  'rules', 'budgets', 'sketch', 'bind', 'open', 'free', 'fn', 'async', 'provides', 'uses',
  'param', 'effects', 'none', 'let', 'for', 'in', 'is', 'where', 'given', 'with', 'under', 'tol',
  'except', 'because', 'then', 'true', 'false',
];

// An entry's last qualifiers: `tol`, `except { … }`, `because "…"`, then attributes
// (`@allow(float_compare, because: "…")`).
const entryRest = ($) => [
  optional($.tolerance),
  optional(seq('except', '{', $._globs, '}')),
  optional(seq('because', $.string)),
  repeat($.attribute),
];

const commaSep1 = (rule) => seq(rule, repeat(seq(',', rule)));
const commaSepTrail = (rule) => optional(seq(commaSep1(rule), optional(',')));

/**
 * The operator layers from `||` down to a primary. `p` prefixes the rule names; a family with
 * a prefix aliases its nodes to the unprefixed ones, so every family gives the same tree.
 */
function layers(p, { records, rangeTo }) {
  const r = (name) => ($) => $[name];
  const node = (name) => ($) => (p ? alias($[p + name], $[name]) : $[name]);
  const rules = {
    ['_' + p + 'or']: ($) => choice(node('or_expression')($), r('_' + p + 'and')($)),
    [p + 'or_expression']: ($) => seq(r('_' + p + 'or')($), '||', r('_' + p + 'and')($)),
    ['_' + p + 'and']: ($) => choice(node('and_expression')($), r('_' + p + 'cmp')($)),
    [p + 'and_expression']: ($) => seq(r('_' + p + 'and')($), '&&', r('_' + p + 'cmp')($)),
    ['_' + p + 'cmp']: ($) =>
      choice(node('comparison')($), node('is_expression')($), node('in_expression')($), r('_' + p + 'rng')($)),
    [p + 'comparison']: ($) =>
      seq(r('_' + p + 'rng')($), repeat1(seq(field('operator', $.comparison_operator), r('_' + p + 'rng')($)))),
    [p + 'is_expression']: ($) => seq(r('_' + p + 'rng')($), 'is', $.pattern),
    [p + 'in_expression']: ($) => seq(r('_' + p + 'rng')($), 'in', r('_' + p + 'rng')($)),
    ['_' + p + 'rng']: ($) => choice(node('range_expression')($), r('_' + p + 'add')($)),
    [p + 'range_expression']: ($) => {
      const op = choice('..', '..=');
      const bounded = seq(r('_' + p + 'add')($), op, r('_' + p + 'add')($));
      return rangeTo ? choice(bounded, seq(op, r('_' + p + 'add')($))) : bounded;
    },
    ['_' + p + 'add']: ($) => choice(node('additive_expression')($), r('_' + p + 'mul')($)),
    [p + 'additive_expression']: ($) =>
      seq(r('_' + p + 'add')($), field('operator', choice('+', '-')), r('_' + p + 'mul')($)),
    ['_' + p + 'mul']: ($) => choice(node('multiplicative_expression')($), r('_' + p + 'unary')($)),
    [p + 'multiplicative_expression']: ($) =>
      seq(r('_' + p + 'mul')($), field('operator', choice('*', '/', '%')), r('_' + p + 'unary')($)),
    ['_' + p + 'unary']: ($) => choice(node('unary_expression')($), r('_' + p + 'pow')($)),
    [p + 'unary_expression']: ($) => seq(field('operator', choice('-', '!')), r('_' + p + 'unary')($)),
    ['_' + p + 'pow']: ($) => choice(node('power_expression')($), r('_' + p + 'postfix')($)),
    [p + 'power_expression']: ($) => seq(r('_' + p + 'postfix')($), '^', r('_' + p + 'unary')($)),
    ['_' + p + 'postfix']: ($) =>
      choice(
        r('_' + p + 'primary')($),
        node('field_expression')($),
        node('call_expression')($),
        node('with_expression')($),
      ),
    [p + 'field_expression']: ($) => seq(r('_' + p + 'postfix')($), '.', field('field', $._any_name)),
    [p + 'call_expression']: ($) =>
      seq(field('function', r('_' + p + 'postfix')($)), '(', optional($.arguments), ')'),
    [p + 'with_expression']: ($) => seq(r('_' + p + 'postfix')($), 'with', $.record_init),
    ['_' + p + 'primary']: ($) => {
      const xs = [$.number, $.number_with_unit, $.string, $.boolean, $.path, $.row_field, $.parenthesized, $.list];
      if (records) xs.push($.record_literal, $.record_init);
      return choice(...xs);
    },
  };
  return rules;
}

module.exports = grammar({
  name: 'assay',

  word: ($) => $.identifier,

  extras: ($) => [/\s/, $.comment],

  rules: {
    source_file: ($) => seq($.package_declaration, repeat(choice($.use_declaration, $._item))),

    // ---------- packages and imports ----------
    package_declaration: ($) => seq('package', field('name', $.path)),
    use_declaration: ($) => seq('use', $.identifier, optional(seq('::', $._use_rest))),
    _use_rest: ($) => choice($.use_item, '*', $.use_list),
    use_list: ($) => seq('{', commaSep1($.use_item), optional(','), '}'),
    use_item: ($) => seq($._any_name, optional(seq('::', $._use_rest))),

    _item: ($) =>
      choice(
        $.unit_declaration, $.type_declaration, $.record_declaration, $.enum_declaration,
        $.interface_declaration, $.external_declaration, $.component_declaration, $.view_declaration,
        $.subsystem_declaration, $.store_declaration, $.frame_declaration, $.surface_declaration,
        $.machine_declaration, $.invariants_block, $.laws_block, $.formula_block, $.rules_block,
        $.budgets_block, $.sketch_block, $.open_declaration, $.free_declaration, $.bind_declaration,
      ),

    // ---------- names, paths, attributes ----------
    // After `::`, `.`, `@` and `=` in a binding only a name can follow, so keywords are names there.
    _any_name: ($) => choice($.identifier, ...KEYWORDS.map((k) => alias(k, $.identifier))),
    path: ($) => seq($.identifier, repeat(seq('::', $._any_name))),
    collection_path: ($) => seq($.path, repeat(seq('.', choice($._any_name, '*')))),
    glob: ($) => seq($.path, optional('*')),
    _globs: ($) => commaSep1($.glob),
    attribute: ($) => seq('@', field('name', $._any_name), optional(seq('(', optional($.arguments), ')'))),

    // ---------- types ----------
    unit_declaration: ($) => seq('unit', field('name', $.identifier), optional(seq('=', $._expression))),
    type_declaration: ($) => seq('type', field('name', $.identifier), optional(seq('=', $.type_expression))),
    type_expression: ($) => seq($._type_ref, repeat($.attribute)),
    _type_ref: ($) => choice($.type_reference, $.tuple_type),
    type_reference: ($) =>
      seq(field('name', $.path), optional(seq('<', commaSep1($.type_expression), '>'))),
    tuple_type: ($) => seq('(', optional(commaSep1($.type_expression)), ')'),
    record_declaration: ($) =>
      seq('record', field('name', $.identifier), '{', commaSepTrail(choice($.field_declaration, $.open_marker)), '}'),
    open_marker: ($) => '..',
    field_declaration: ($) => seq(field('name', $.identifier), ':', field('type', $.type_expression)),
    enum_declaration: ($) => seq('enum', field('name', $.identifier), '{', commaSepTrail($.variant), '}'),
    variant: ($) =>
      seq(
        field('name', $.identifier),
        optional(
          choice(
            seq('(', commaSep1($.type_expression), ')'),
            seq('{', commaSep1($.field_declaration), optional(','), '}'),
          ),
        ),
      ),

    // ---------- interfaces, externals, components, views, surfaces: one body ----------
    interface_declaration: ($) => seq('interface', field('name', $.identifier), repeat($.attribute), $.body),
    external_declaration: ($) => seq('external', field('name', $.identifier), repeat($.attribute), $.body),
    component_declaration: ($) => seq('component', field('name', $.identifier), repeat($.attribute), $.body),
    view_declaration: ($) => seq('view', field('name', $.identifier), repeat($.attribute), $.body),
    surface_declaration: ($) => seq('surface', field('name', $.identifier), repeat($.attribute), $.body),
    body: ($) => seq('{', repeat($._member), '}'),
    _member: ($) => choice($.function_signature, $.effects, $.provides, $.uses, $.param_declaration),
    provides: ($) => seq('provides', commaSep1($.path)),
    uses: ($) => seq('uses', commaSep1($.path)),
    param_declaration: ($) => seq('param', field('name', $.identifier), ':', field('type', $.type_expression)),
    function_signature: ($) =>
      seq(
        optional('async'),
        'fn',
        field('name', $.identifier),
        '(',
        commaSepTrail($.parameter),
        ')',
        optional(seq('->', field('result', $._type_ref))),
        repeat($.attribute),
        optional(seq('{', optional($.effects), '}')),
      ),
    parameter: ($) => seq(field('name', $.identifier), ':', field('type', $.type_expression)),
    effects: ($) => seq('effects', choice('none', commaSep1($.effect))),
    effect: ($) =>
      seq(
        $.identifier,
        repeat(seq('.', $.identifier)),
        optional(seq('(', commaSep1($.collection_path), ')')),
      ),

    // ---------- system structure ----------
    subsystem_declaration: ($) => seq('subsystem', field('name', $.identifier), '{', commaSepTrail($.path), '}'),
    store_declaration: ($) =>
      seq(
        'store',
        field('name', $.identifier),
        ':',
        field('kind', $.identifier),
        optional(seq('{', repeat($.frame_declaration), '}')),
      ),
    frame_declaration: ($) =>
      seq(
        'frame',
        field('name', $.identifier),
        repeat($.attribute),
        '{',
        commaSepTrail(choice($.field_declaration, $.open_marker)),
        '}',
      ),
    machine_declaration: ($) =>
      seq(
        'machine',
        field('name', $.identifier),
        optional(seq('for', $.collection_path)),
        '{',
        repeat($.transition),
        '}',
      ),
    transition: ($) => seq($.identifier, '->', $.identifier, repeat(seq('|', $.identifier))),

    // ---------- checked clauses ----------
    //   name: body [given …] [where …] [under …] [tol …] [except { … }] [because "…"]
    invariants_block: ($) => seq('invariants', optional($.tolerance), '{', repeat($.entry), '}'),
    rules_block: ($) => seq('rules', '{', repeat($.entry), '}'),
    budgets_block: ($) => seq('budgets', '{', repeat($.entry), '}'),
    formula_block: ($) =>
      seq('formula', field('component', $.path), '.', field('operation', $.identifier), '{', repeat($._statement), '}'),
    laws_block: ($) =>
      seq('laws', 'for', commaSep1($._binder), repeat($._law_modifier), '{', repeat($._law_statement), '}'),
    _binder: ($) => choice($.generated_binder, $.data_binder),
    generated_binder: ($) =>
      seq(
        field('name', $.identifier),
        ':',
        field('type', $.type_expression),
        optional(seq('except', '{', $._globs, '}')),
      ),
    data_binder: ($) => seq(field('name', $.identifier), 'in', $.collection_path),
    _law_modifier: ($) => choice($.where_clause, $.given_clause, $.under_clause, $.tolerance),
    where_clause: ($) => seq('where', $._condition),
    given_clause: ($) => seq('given', commaSep1($.given)),
    under_clause: ($) => seq('under', commaSep1($._condition)),
    given: ($) =>
      choice(seq(field('target', $.target), '=', $._condition), seq(field('target', $.target), 'is', $.pattern)),
    target: ($) => seq($.identifier, repeat(seq('.', $._any_name))),
    _statement: ($) => choice($.let_statement, $.entry),
    // Only a law's entry runs `under` faults or a crash.
    _law_statement: ($) => choice($.let_statement, alias($.law_entry, $.entry)),
    let_statement: ($) =>
      seq('let', field('name', $.identifier), optional(seq(':', $.type_expression)), '=', $._expression),
    entry: ($) =>
      seq(
        field('name', $.identifier),
        ':',
        field('body', $._entry_expression),
        optional($.given_clause),
        optional($.where_clause),
        ...entryRest($),
      ),
    law_entry: ($) =>
      seq(
        field('name', $.identifier),
        ':',
        field('body', $._entry_expression),
        optional($.given_clause),
        optional($.where_clause),
        optional($.under_clause),
        ...entryRest($),
      ),
    tolerance: ($) => seq('tol', commaSep1($._condition)),

    // ---------- sketches and decisions ----------
    sketch_block: ($) =>
      seq('sketch', $.string, '{', repeat(choice($._statement, $.function_signature, $.effects, $.laws_block, $.open_declaration)), '}'),
    open_declaration: ($) => seq('open', $.string),
    free_declaration: ($) => seq('free', $.string, '{', repeat($.string), '}'),

    // ---------- bindings ----------
    bind_declaration: ($) =>
      seq(
        'bind',
        field('name', $.path),
        '=',
        field('language', $.identifier),
        '(',
        $.string,
        ')',
        '{',
        repeat($.bind_entry),
        '}',
      ),
    bind_entry: ($) =>
      seq(field('name', $.identifier), '=', field('kind', $._any_name), optional(seq('(', optional($.arguments), ')'))),

    // ---------- expressions ----------
    _expression: ($) => choice($.then_expression, $._implies),
    then_expression: ($) => seq($._implies, 'then', $._expression),
    _implies: ($) => choice($.implies_expression, $._quantified),
    implies_expression: ($) => seq($._quantified, '=>', $._implies),
    _quantified: ($) => choice($.forall_expression, $._filtered),
    forall_expression: ($) =>
      seq('for', field('name', $.identifier), 'in', $._postfix, optional(seq('where', $._or)), ':', $._quantified),
    _filtered: ($) => choice($.filter_expression, $._or),
    filter_expression: ($) => seq($._or, 'where', $._or),

    // An entry's body: no filter at its outer level.
    _entry_expression: ($) => choice(alias($.entry_then, $.then_expression), $._entry_implies),
    entry_then: ($) => seq($._entry_implies, 'then', $._entry_expression),
    _entry_implies: ($) => choice(alias($.entry_implies, $.implies_expression), $._entry_quantified),
    entry_implies: ($) => seq($._entry_quantified, '=>', $._entry_implies),
    _entry_quantified: ($) => choice(alias($.entry_forall, $.forall_expression), $._or),
    entry_forall: ($) =>
      seq('for', field('name', $.identifier), 'in', $._postfix, optional(seq('where', $._or)), ':', $._entry_quantified),

    // A condition in a clause head: no record literal, no filter.
    _condition: ($) => $._c_or,

    ...layers('', { records: true, rangeTo: true }),
    ...layers('c_', { records: false, rangeTo: false }),

    comparison_operator: ($) => choice('==', '!=', '<=', '>=', '<', '>'),
    row_field: ($) => seq('.', $._any_name),
    parenthesized: ($) => seq('(', optional($.arguments), ')'),
    arguments: ($) => seq(commaSep1($._argument), optional(',')),
    _argument: ($) => choice($._expression, $.open_range, $.named_argument),
    named_argument: ($) => seq(field('name', choice($.identifier, alias('because', $.identifier))), ':', choice($._expression, $.open_range)),
    open_range: ($) => seq($._add, '..'),
    list: ($) => seq('[', commaSepTrail(choice($._expression, $.open_range)), ']'),
    record_literal: ($) => seq(field('type', $.path), $.record_init),
    record_init: ($) => seq('{', commaSepTrail($.field_init), '}'),
    field_init: ($) => seq(field('name', $.identifier), ':', $._expression),
    pattern: ($) =>
      choice($.wildcard, $.number, $.string, seq($.path, optional(seq('(', commaSep1($.pattern), ')')))),
    wildcard: ($) => '_',

    // ---------- tokens ----------
    boolean: ($) => choice('true', 'false'),
    number: ($) => /\d[\d_]*(\.\d+)?([eE][-+]?\d+)?/,
    // No space before the unit: 500[ms], 50[req/s].
    number_with_unit: ($) => /\d[\d_]*(\.\d+)?([eE][-+]?\d+)?\[[^\]\n]*\]/,
    string: ($) => /"([^"\\\n]|\\.)*"/,
    identifier: ($) => /[A-Za-z_][A-Za-z0-9_]*/,
    // `///` is a doc comment; queries tell them apart by text.
    comment: ($) => token(seq('//', /[^\n]*/)),
  },
});
