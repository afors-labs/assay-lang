//! The core IR (reference §8.1): every checked clause in one shape.
//!
//! > for inputs drawn from these binders, with these values fixed and these refinements,
//! > keeping the cases these assumptions allow, this body holds (within this tolerance).
//!
//! Lowering removes the conveniences of the surface language: names are resolved and
//! qualified, variants are written in full, records are built field by field in declaration
//! order, literals carry the type and unit they take from context, comparison chains are
//! split, `where` filters become rows with a name, a fallible call says whether its `Err`
//! fails the case, and the relational forms (`increasing`, `convex`, `homogeneous`, `slope`)
//! become functions of the input they vary. The runtime and every emitter work from this
//! form only.
//!
//! The IR is plain data, serialised deterministically: the same spec gives the same IR.

pub mod lower;
pub mod print;

use serde::Serialize;

pub use lower::{lower, lower_all, lower_surfaces};

/// The last segment of a qualified name (`pkg::Foo` → `Foo`).
pub fn short(q: &str) -> &str {
    q.rsplit("::").next().unwrap_or(q)
}

/// The IR of one or more spec files: their checks, and the definitions those use.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Module {
    pub checks: Vec<Check>,
    /// Records, enums and opaque types the checks use, by qualified name.
    pub types: Vec<TypeDef>,
    /// Interfaces, components and externals the checks use, by qualified name. For stateful
    /// checks, also the components that write the stores they read, and what those use.
    pub ifaces: Vec<IfaceDef>,
    /// The stores the checks read, with their tables.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stores: Vec<StoreDef>,
    /// The machines on those stores' columns.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub machines: Vec<MachineDef>,
    /// What wasn't lowered, and why.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Origin {
    pub package: String,
    pub file: String,
    pub line: usize,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    /// Runs over generated or existing inputs.
    Law,
    /// No free inputs: one case.
    Example,
    /// Holds of stored state after every step of every stateful law.
    Invariant,
    /// A formula agrees with a reference operation (`reference(…)`).
    Reference,
    /// A formula converges as a parameter grows (`converges(…)`).
    Converges,
    /// A measured limit (`budgets`).
    Budget,
    /// `@concurrency(…, linearizable: M)`: overlapping calls from several threads give results
    /// some one-at-a-time order of the same calls on the model `M` gives (the body names `M`).
    Linearizable,
    /// `@delivery(…)`: how many times a message sent arrives.
    Delivery,
    /// `@ordering(…)`: the order messages arrive in.
    Ordering,
    /// `@cancel_safe`: dropping the operation part-way loses nothing and leaves nothing half done.
    CancelSafe,
}

/// One checked clause.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Check {
    /// The clause's name: its identity in reports and diffs.
    pub name: String,
    pub kind: CheckKind,
    pub origin: Origin,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    /// For a formula: the operation it describes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<Subject>,
    pub binders: Vec<Binder>,
    /// Inputs fixed to a value (`given path = v`) or a shape (`given path is P`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fixed: Vec<Fix>,
    /// Simple ordered bounds in `where`: they bound the generator instead of filtering.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refine: Vec<Refine>,
    /// Other `where` conditions: cases they reject count towards vacuity.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub assume: Vec<Expr>,
    /// `under faults(…), crash`: a stateful law, run against a fixture.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub under: Option<Under>,
    /// The tolerance of the comparisons marked `tolerant` and of the relational forms.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tol: Option<Vec<Tol>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub because: Option<String>,
    pub body: Expr,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Subject {
    pub component: String,
    pub op: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Binder {
    /// `x: T`: generated values of a type.
    Gen { name: String, ty: TypeRef },
    /// `p: Interface`: every component that provides it (less `except`), with generated
    /// parameters.
    Impl { name: String, iface: String, components: Vec<String> },
    /// `x in C`: existing data.
    Data { name: String, coll: Expr },
}

impl Binder {
    pub fn name(&self) -> &str {
        match self {
            Binder::Gen { name, .. } | Binder::Impl { name, .. } | Binder::Data { name, .. } => name,
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Fix {
    /// `given o.right = Call`, or an external's response `given Payments.charge = Err(Declined)`.
    Value { path: Vec<String>, value: Expr },
    /// `given r is Ok(x)`.
    Shape { path: Vec<String>, pattern: Pat },
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Refine {
    pub path: Vec<String>,
    pub op: CmpOp,
    pub value: Expr,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Under {
    /// Externals whose every declared error (and a timeout) is injected at every call.
    pub faults: Vec<String>,
    /// Stop and restart between every pair of effectful operations.
    pub crash: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Tol {
    Abs { value: Expr },
    Rel { value: Expr },
    Ulps { value: Expr },
    Exact,
}

// ---------------------------------------------------------------- types

/// A type at one use, with the refinements that bound its values.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct TypeRef {
    pub ty: Type,
    /// The unit of a number, as written in `@unit(…)`; none for a dimensionless one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<Range>,
    /// `@where(…)` predicates over `self`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<Expr>,
    /// The alias it was written as (`Money`), if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
}

impl TypeRef {
    pub fn of(ty: Type) -> TypeRef {
        TypeRef { ty, unit: None, range: None, checks: Vec::new(), alias: None }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Range {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lo: Option<Expr>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hi: Option<Expr>,
    pub inclusive: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Type {
    /// `bool`, the integers, `f64`, `decimal`, `string`, `bytes`, `id`, `date`, `timestamp`,
    /// `duration`, and `()`.
    Prim {
        name: String,
    },
    /// A record, enum or opaque type.
    Named {
        name: String,
    },
    List {
        of: Box<TypeRef>,
    },
    Set {
        of: Box<TypeRef>,
    },
    Map {
        key: Box<TypeRef>,
        value: Box<TypeRef>,
    },
    Option {
        of: Box<TypeRef>,
    },
    Result {
        ok: Box<TypeRef>,
        err: Box<TypeRef>,
    },
    Tuple {
        items: Vec<TypeRef>,
    },
    /// A row of a stored table (`store.table`).
    Row {
        table: String,
    },
    /// An interface, component or external used as a value.
    Iface {
        name: String,
    },
    /// Not resolved (the spec has an error here).
    Unknown {
        text: String,
    },
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct TypeDef {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    pub def: TypeBody,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TypeBody {
    Record {
        fields: Vec<FieldDef>,
        open: bool,
    },
    Enum {
        variants: Vec<VariantDef>,
    },
    /// Named but never looked inside: values come from the binding.
    Opaque,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct FieldDef {
    pub name: String,
    pub ty: TypeRef,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct VariantDef {
    pub name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<TypeRef>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldDef>,
}

/// The kind of an [`IfaceDef`].
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IfaceKind {
    Interface,
    External,
    Component,
    Surface,
    View,
    Sketch,
}

impl IfaceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            IfaceKind::Interface => "interface",
            IfaceKind::External => "external",
            IfaceKind::Component => "component",
            IfaceKind::Surface => "surface",
            IfaceKind::View => "view",
            IfaceKind::Sketch => "sketch",
        }
    }
}

/// The kind of a named item referenced as a value in [`Expr::Item`].
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Unit,
    Type,
    Record,
    Enum,
    Interface,
    External,
    Component,
    Surface,
    View,
    Subsystem,
    Store,
    Frame,
    Table,
    Machine,
    Invariants,
    Laws,
    Formula,
    Rules,
    Budgets,
    Sketch,
    Open,
    Free,
    Bind,
}

impl ItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ItemKind::Unit => "unit",
            ItemKind::Type => "type",
            ItemKind::Record => "record",
            ItemKind::Enum => "enum",
            ItemKind::Interface => "interface",
            ItemKind::External => "external",
            ItemKind::Component => "component",
            ItemKind::Surface => "surface",
            ItemKind::View => "view",
            ItemKind::Subsystem => "subsystem",
            ItemKind::Store => "store",
            ItemKind::Frame => "frame",
            ItemKind::Table => "table",
            ItemKind::Machine => "machine",
            ItemKind::Invariants => "invariants",
            ItemKind::Laws => "laws",
            ItemKind::Formula => "formula",
            ItemKind::Rules => "rules",
            ItemKind::Budgets => "budgets",
            ItemKind::Sketch => "sketch",
            ItemKind::Open => "open",
            ItemKind::Free => "free",
            ItemKind::Bind => "bind",
        }
    }
}

/// `@concurrency(shared | exclusive | immutable, …)`.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Sharing {
    Shared,
    Exclusive,
    Immutable,
}

impl Sharing {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "shared" => Some(Sharing::Shared),
            "exclusive" => Some(Sharing::Exclusive),
            "immutable" => Some(Sharing::Immutable),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Sharing::Shared => "shared",
            Sharing::Exclusive => "exclusive",
            Sharing::Immutable => "immutable",
        }
    }
}

/// `@delivery(at_most_once | at_least_once | exactly_once)`.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    AtMostOnce,
    AtLeastOnce,
    ExactlyOnce,
}

impl Delivery {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "at_most_once" => Some(Delivery::AtMostOnce),
            "at_least_once" => Some(Delivery::AtLeastOnce),
            "exactly_once" => Some(Delivery::ExactlyOnce),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Delivery::AtMostOnce => "at_most_once",
            Delivery::AtLeastOnce => "at_least_once",
            Delivery::ExactlyOnce => "exactly_once",
        }
    }
}

/// `@ordering(unordered | total | per_key)`.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Ordering {
    Unordered,
    Total,
    PerKey,
}

impl Ordering {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "unordered" => Some(Ordering::Unordered),
            "total" => Some(Ordering::Total),
            "per_key" => Some(Ordering::PerKey),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Ordering::Unordered => "unordered",
            Ordering::Total => "total",
            Ordering::PerKey => "per_key",
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct IfaceDef {
    pub name: String,
    pub kind: IfaceKind,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub provides: Vec<String>,
    /// A component's parameters, generated for each case.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<FieldDef>,
    pub ops: Vec<OpDef>,
    /// What a component `uses`: interfaces and externals.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<String>,
    /// The tables a component's effects let it write.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<TableRef>,
    /// What its attributes promise about concurrency and delivery.
    #[serde(skip_serializing_if = "Promises::is_empty")]
    pub promises: Promises,
}

/// The concurrency and delivery attributes of an interface, component or operation (§5).
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct Promises {
    /// `@concurrency(shared | exclusive | immutable, …)`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sharing: Option<Sharing>,
    /// `linearizable: M`: the sequential model, by qualified name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linearizable: Option<String>,
    /// `@delivery(at_most_once | at_least_once | exactly_once)`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Delivery>,
    /// `@ordering(unordered | total | per_key)`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ordering: Option<Ordering>,
    /// `@delivery(…, send: op)`: the operation a message is sent with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send: Option<String>,
    /// `@delivery(…, receive: op)`: the operation it is received with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receive: Option<String>,
    /// `@delivery(…, to: X.op)`: the external operation it leaves through, as `X.op` with `X`
    /// qualified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// `@cancel_safe`, on an operation.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cancel_safe: bool,
}

impl Promises {
    pub fn is_empty(&self) -> bool {
        *self == Promises::default()
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct TableRef {
    pub store: String,
    pub table: String,
}

/// A store (`store db: postgres { … }`): the tables the spec declares, with the columns it uses.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct StoreDef {
    pub name: String,
    pub kind: String,
    pub tables: Vec<TableDef>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct TableDef {
    pub name: String,
    /// The key column: the one marked `@key`, or `id` (added if not declared).
    pub key: String,
    pub columns: Vec<ColumnDef>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ColumnDef {
    pub name: String,
    pub ty: TypeRef,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unique: bool,
}

/// `machine M for store.table.column { … }`: the changes the column may make.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct MachineDef {
    pub name: String,
    pub store: String,
    pub table: String,
    pub column: String,
    pub transitions: Vec<(String, String)>,
    /// States with no transition into them: where a row starts.
    pub initial: Vec<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct OpDef {
    pub name: String,
    pub params: Vec<FieldDef>,
    pub ret: TypeRef,
    pub fallible: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_async: bool,
    #[serde(skip_serializing_if = "Promises::is_empty")]
    pub promises: Promises,
}

// ---------------------------------------------------------------- expressions

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    #[serde(rename = "==")]
    Eq,
    #[serde(rename = "!=")]
    Ne,
    #[serde(rename = "<")]
    Lt,
    #[serde(rename = "<=")]
    Le,
    #[serde(rename = ">")]
    Gt,
    #[serde(rename = ">=")]
    Ge,
}

impl CmpOp {
    pub fn text(self) -> &'static str {
        match self {
            CmpOp::Eq => "==",
            CmpOp::Ne => "!=",
            CmpOp::Lt => "<",
            CmpOp::Le => "<=",
            CmpOp::Gt => ">",
            CmpOp::Ge => ">=",
        }
    }
    /// The same comparison with its sides swapped: `0 < x` is `x > 0`.
    pub fn flip(self) -> CmpOp {
        match self {
            CmpOp::Lt => CmpOp::Gt,
            CmpOp::Le => CmpOp::Ge,
            CmpOp::Gt => CmpOp::Lt,
            CmpOp::Ge => CmpOp::Le,
            x => x,
        }
    }
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArithOp {
    #[serde(rename = "+")]
    Add,
    #[serde(rename = "-")]
    Sub,
    #[serde(rename = "*")]
    Mul,
    #[serde(rename = "/")]
    Div,
    #[serde(rename = "%")]
    Rem,
    #[serde(rename = "^")]
    Pow,
}

impl ArithOp {
    pub fn text(self) -> &'static str {
        match self {
            ArithOp::Add => "+",
            ArithOp::Sub => "-",
            ArithOp::Mul => "*",
            ArithOp::Div => "/",
            ArithOp::Rem => "%",
            ArithOp::Pow => "^",
        }
    }
}

/// A literal, read as the type it meets: `100` given to an `f64` field is a float.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Lit {
    Bool(bool),
    Int(String),
    Float(String),
    /// Read exactly, never through `f64`.
    Decimal(String),
    Text(String),
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Named {
    pub name: String,
    pub value: Expr,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Rel {
    Increasing,
    Decreasing,
    Convex,
    Concave,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Expr {
    Lit {
        value: Lit,
        #[serde(skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    /// A binder, `let`, quantifier, row or pattern variable.
    Var {
        name: String,
    },
    /// A component parameter, inside a formula.
    Param {
        name: String,
    },
    /// A named item used as a value: a component, external, store or table.
    Item {
        name: String,
        kind: ItemKind,
    },
    Field {
        of: Box<Expr>,
        name: String,
    },
    /// The field of every element of a collection: `txns.amount`.
    Project {
        of: Box<Expr>,
        name: String,
    },
    Variant {
        ty: String,
        name: String,
        args: Vec<Expr>,
    },
    /// Every field, in declaration order. `ty` is `None` for an anonymous record whose type
    /// the spec leaves to the std function it goes to (`at: { steps: 2000 }`).
    Record {
        ty: Option<String>,
        fields: Vec<Named>,
    },
    Update {
        of: Box<Expr>,
        fields: Vec<Named>,
    },
    Tuple {
        items: Vec<Expr>,
    },
    List {
        items: Vec<Expr>,
    },
    /// A call to an operation. `on` is the value it's called on (a binder or component);
    /// none for a sketch's own function. `unwrap`: an `Err` fails the case (§7.3).
    Call {
        #[serde(skip_serializing_if = "Option::is_none")]
        on: Option<Box<Expr>>,
        owner: String,
        name: String,
        args: Vec<Expr>,
        fallible: bool,
        unwrap: bool,
    },
    /// An operation named but not called: an argument to `reference(…)`, or the recorded calls
    /// to an external (`count(Payments.charge where …)`).
    OpRef {
        #[serde(skip_serializing_if = "Option::is_none")]
        on: Option<Box<Expr>>,
        owner: String,
        name: String,
    },
    /// A std function, with its named arguments.
    Std {
        name: String,
        args: Vec<Expr>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        named: Vec<Named>,
    },
    Neg {
        x: Box<Expr>,
    },
    Not {
        x: Box<Expr>,
    },
    Arith {
        arith: ArithOp,
        a: Box<Expr>,
        b: Box<Expr>,
    },
    /// `tolerant`: compared within the check's tolerance (`f64` and `decimal` operands).
    Cmp {
        cmp: CmpOp,
        a: Box<Expr>,
        b: Box<Expr>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        tolerant: bool,
    },
    And {
        items: Vec<Expr>,
    },
    Or {
        items: Vec<Expr>,
    },
    Implies {
        a: Box<Expr>,
        b: Box<Expr>,
    },
    Is {
        value: Box<Expr>,
        pattern: Pat,
    },
    In {
        value: Box<Expr>,
        coll: Box<Expr>,
    },
    Range {
        #[serde(skip_serializing_if = "Option::is_none")]
        lo: Option<Box<Expr>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        hi: Option<Box<Expr>>,
        inclusive: bool,
    },
    /// The elements of `coll` for which `pred` holds, with the element named `row`.
    Filter {
        coll: Box<Expr>,
        row: String,
        pred: Box<Expr>,
    },
    Forall {
        var: String,
        coll: Box<Expr>,
        pred: Box<Expr>,
    },
    Let {
        name: String,
        value: Box<Expr>,
        body: Box<Expr>,
    },
    /// Run an action, then check.
    Then {
        action: Box<Expr>,
        check: Box<Expr>,
    },
    /// `increasing(e, m.spot)`: `f` is `e` with the input at `at` replaced by `var`; the runtime
    /// compares `f` at points along that input's range.
    Rel {
        rel: Rel,
        var: String,
        at: Box<Expr>,
        f: Box<Expr>,
    },
    /// `homogeneous(e, x, y)`: `f` is `e` with each input at `at` scaled by `var`; it must
    /// equal `var * e`.
    Homogeneous {
        var: String,
        at: Vec<Expr>,
        f: Box<Expr>,
    },
    /// `slope(e, x)`: the derivative of `f` (in `var`) at the input's value.
    Slope {
        var: String,
        at: Box<Expr>,
        f: Box<Expr>,
    },
    /// Not lowered: the source has an error here.
    Unknown {
        text: String,
    },
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Pat {
    Wild,
    Bind {
        name: String,
    },
    Lit {
        value: Box<Expr>,
    },
    /// `Ok(x)`, `Err(Declined)`, `Right::Call`. `ty` is `Result` or `Option` for those.
    Variant {
        ty: String,
        name: String,
        args: Vec<Pat>,
    },
}

impl Pat {
    /// Whether this pattern binds `name`.
    pub fn binds(&self, name: &str) -> bool {
        match self {
            Pat::Bind { name: n } => n == name,
            Pat::Variant { args, .. } => args.iter().any(|a| a.binds(name)),
            _ => false,
        }
    }

    /// Appends every variable name this pattern binds to `out`.
    pub fn collect_binds(&self, out: &mut Vec<String>) {
        match self {
            Pat::Bind { name } => out.push(name.clone()),
            Pat::Variant { args, .. } => args.iter().for_each(|a| a.collect_binds(out)),
            _ => {}
        }
    }
}

impl Expr {
    pub fn var(name: &str) -> Expr {
        Expr::Var { name: name.to_string() }
    }

    /// Whether any direct sub-expression satisfies `f` (zero allocations, short-circuiting).
    pub fn any_child<'a>(&'a self, mut f: impl FnMut(&'a Expr) -> bool) -> bool {
        match self {
            Expr::Lit { .. } | Expr::Var { .. } | Expr::Param { .. } | Expr::Item { .. } | Expr::Unknown { .. } => {
                false
            }
            Expr::Field { of, .. } | Expr::Project { of, .. } => f(of),
            Expr::Variant { args, .. } => args.iter().any(f),
            Expr::Record { fields, .. } => fields.iter().any(|x| f(&x.value)),
            Expr::Update { of, fields } => f(of) || fields.iter().any(|x| f(&x.value)),
            Expr::Tuple { items } | Expr::List { items } | Expr::And { items } | Expr::Or { items } => {
                items.iter().any(f)
            }
            Expr::Call { on, args, .. } => on.as_deref().is_some_and(&mut f) || args.iter().any(f),
            Expr::OpRef { on, .. } => on.as_deref().is_some_and(f),
            Expr::Std { args, named, .. } => args.iter().any(&mut f) || named.iter().any(|n| f(&n.value)),
            Expr::Neg { x } | Expr::Not { x } => f(x),
            Expr::Arith { a, b, .. } | Expr::Cmp { a, b, .. } | Expr::Implies { a, b } => f(a) || f(b),
            Expr::Is { value, .. } => f(value),
            Expr::In { value, coll } => f(value) || f(coll),
            Expr::Range { lo, hi, .. } => lo.as_deref().is_some_and(&mut f) || hi.as_deref().is_some_and(f),
            Expr::Filter { coll, pred, .. } | Expr::Forall { coll, pred, .. } => f(coll) || f(pred),
            Expr::Let { value, body, .. } => f(value) || f(body),
            Expr::Then { action, check } => f(action) || f(check),
            Expr::Rel { at, f: body, .. } | Expr::Slope { at, f: body, .. } => f(at) || f(body),
            Expr::Homogeneous { at, f: body, .. } => at.iter().any(&mut f) || f(body),
        }
    }

    /// The direct sub-expressions.
    pub fn children(&self) -> Vec<&Expr> {
        let mut v: Vec<&Expr> = Vec::new();
        self.any_child(|c| {
            v.push(c);
            false
        });
        v
    }

    /// A copy with every direct sub-expression replaced by `g` of it.
    pub fn map_children(&self, g: &mut dyn FnMut(&Expr) -> Expr) -> Expr {
        let mut bx = |e: &Expr| Box::new(g(e));
        match self {
            Expr::Lit { .. } | Expr::Var { .. } | Expr::Param { .. } | Expr::Item { .. } | Expr::Unknown { .. } => {
                self.clone()
            }
            Expr::Field { of, name } => Expr::Field { of: bx(of), name: name.clone() },
            Expr::Project { of, name } => Expr::Project { of: bx(of), name: name.clone() },
            Expr::Variant { ty, name, args } => {
                Expr::Variant { ty: ty.clone(), name: name.clone(), args: args.iter().map(|a| *bx(a)).collect() }
            }
            Expr::Record { ty, fields } => Expr::Record {
                ty: ty.clone(),
                fields: fields.iter().map(|f| Named { name: f.name.clone(), value: *bx(&f.value) }).collect(),
            },
            Expr::Update { of, fields } => {
                let of = bx(of);
                Expr::Update {
                    of,
                    fields: fields.iter().map(|f| Named { name: f.name.clone(), value: *bx(&f.value) }).collect(),
                }
            }
            Expr::Tuple { items } => Expr::Tuple { items: items.iter().map(|a| *bx(a)).collect() },
            Expr::List { items } => Expr::List { items: items.iter().map(|a| *bx(a)).collect() },
            Expr::And { items } => Expr::And { items: items.iter().map(|a| *bx(a)).collect() },
            Expr::Or { items } => Expr::Or { items: items.iter().map(|a| *bx(a)).collect() },
            Expr::Call { on, owner, name, args, fallible, unwrap } => {
                let on = on.as_deref().map(&mut bx);
                Expr::Call {
                    on,
                    owner: owner.clone(),
                    name: name.clone(),
                    args: args.iter().map(|a| *bx(a)).collect(),
                    fallible: *fallible,
                    unwrap: *unwrap,
                }
            }
            Expr::OpRef { on, owner, name } => {
                Expr::OpRef { on: on.as_deref().map(&mut bx), owner: owner.clone(), name: name.clone() }
            }
            Expr::Std { name, args, named } => {
                let args = args.iter().map(|a| *bx(a)).collect();
                Expr::Std {
                    name: name.clone(),
                    args,
                    named: named.iter().map(|n| Named { name: n.name.clone(), value: *bx(&n.value) }).collect(),
                }
            }
            Expr::Neg { x } => Expr::Neg { x: bx(x) },
            Expr::Not { x } => Expr::Not { x: bx(x) },
            Expr::Arith { arith, a, b } => Expr::Arith { arith: *arith, a: bx(a), b: bx(b) },
            Expr::Cmp { cmp, a, b, tolerant } => Expr::Cmp { cmp: *cmp, a: bx(a), b: bx(b), tolerant: *tolerant },
            Expr::Implies { a, b } => Expr::Implies { a: bx(a), b: bx(b) },
            Expr::Is { value, pattern } => Expr::Is { value: bx(value), pattern: pattern.clone() },
            Expr::In { value, coll } => Expr::In { value: bx(value), coll: bx(coll) },
            Expr::Range { lo, hi, inclusive } => {
                let lo = lo.as_deref().map(&mut bx);
                Expr::Range { lo, hi: hi.as_deref().map(&mut bx), inclusive: *inclusive }
            }
            Expr::Filter { coll, row, pred } => Expr::Filter { coll: bx(coll), row: row.clone(), pred: bx(pred) },
            Expr::Forall { var, coll, pred } => Expr::Forall { var: var.clone(), coll: bx(coll), pred: bx(pred) },
            Expr::Let { name, value, body } => Expr::Let { name: name.clone(), value: bx(value), body: bx(body) },
            Expr::Then { action, check } => Expr::Then { action: bx(action), check: bx(check) },
            Expr::Rel { rel, var, at, f } => Expr::Rel { rel: rel.clone(), var: var.clone(), at: bx(at), f: bx(f) },
            Expr::Homogeneous { var, at, f } => {
                Expr::Homogeneous { var: var.clone(), at: at.iter().map(|a| *bx(a)).collect(), f: bx(f) }
            }
            Expr::Slope { var, at, f } => Expr::Slope { var: var.clone(), at: bx(at), f: bx(f) },
        }
    }

    /// Rewrites top-down wherever `f` gives a replacement (outermost match wins).
    pub fn rewrite(&self, f: &dyn Fn(&Expr) -> Option<Expr>) -> Expr {
        match f(self) {
            Some(r) => r,
            None => self.map_children(&mut |c| c.rewrite(f)),
        }
    }

    /// Whether `self` (as the antecedent of `=>`) binds `name` via `x is P` or a conjunction of them.
    pub fn is_binds(&self, name: &str) -> bool {
        match self {
            Expr::Is { pattern, .. } => pattern.binds(name),
            Expr::And { items } => items.iter().any(|x| x.is_binds(name)),
            _ => false,
        }
    }

    /// Appends every variable name bound by `x is P` (or conjunctions of them) in `self`.
    pub fn collect_is_binds(&self, out: &mut Vec<String>) {
        match self {
            Expr::Is { pattern, .. } => pattern.collect_binds(out),
            Expr::And { items } => items.iter().for_each(|x| x.collect_is_binds(out)),
            _ => {}
        }
    }

    /// Whether variable `name` occurs free in the expression.
    pub fn mentions(&self, name: &str) -> bool {
        match self {
            Expr::Var { name: n } => n == name,
            Expr::Forall { var, coll, pred } => coll.mentions(name) || (var != name && pred.mentions(name)),
            Expr::Filter { coll, row, pred } => coll.mentions(name) || (row != name && pred.mentions(name)),
            Expr::Let { name: n, value, body } => value.mentions(name) || (n != name && body.mentions(name)),
            Expr::Implies { a, b } => a.mentions(name) || (!a.is_binds(name) && b.mentions(name)),
            Expr::Rel { var, at, f, .. } | Expr::Slope { var, at, f } => {
                at.mentions(name) || (var != name && f.mentions(name))
            }
            Expr::Homogeneous { var, at, f } => {
                at.iter().any(|x| x.mentions(name)) || (var != name && f.mentions(name))
            }
            e => e.any_child(|c| c.mentions(name)),
        }
    }

    /// Whether this expression is a constant literal, variant of constants, or negation of one.
    pub fn is_const(&self) -> bool {
        match self {
            Expr::Lit { .. } | Expr::Variant { .. } => !self.any_child(|c| !c.is_const()),
            Expr::Neg { x } => x.is_const(),
            _ => false,
        }
    }

    /// The path of a field chain on a variable: `m.spot` is `["m", "spot"]`.
    pub fn path(&self) -> Option<Vec<String>> {
        match self {
            Expr::Var { name } => Some(vec![name.clone()]),
            Expr::Field { of, name } => {
                let mut p = of.path()?;
                p.push(name.clone());
                Some(p)
            }
            _ => None,
        }
    }
}

/// Serialises a module as JSON, deterministically.
pub fn json(m: &Module) -> String {
    serde_json::to_string_pretty(m).expect("the IR serialises")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The values the vocabulary lists for `@name` (§14), which the language server completes
    /// and `N010` checks.
    fn listed(name: &str) -> Vec<String> {
        assay_check::vocab::vocab().attribute.iter().find(|a| a.name == name).unwrap().values.clone()
    }

    /// The vocabulary's list and what the lowering accepts are the same set.
    #[test]
    fn the_attribute_values_listed_are_the_values_parsed() {
        // The `match`es have no wildcard, so a variant added to an enum stops this compiling
        // until it is listed here (and so, by the assertions below, in the vocabulary).
        let sharing = [Sharing::Shared, Sharing::Exclusive, Sharing::Immutable];
        let delivery = [Delivery::AtMostOnce, Delivery::AtLeastOnce, Delivery::ExactlyOnce];
        let ordering = [Ordering::Unordered, Ordering::Total, Ordering::PerKey];
        for s in sharing {
            match s {
                Sharing::Shared | Sharing::Exclusive | Sharing::Immutable => {}
            }
        }
        for d in delivery {
            match d {
                Delivery::AtMostOnce | Delivery::AtLeastOnce | Delivery::ExactlyOnce => {}
            }
        }
        for o in ordering {
            match o {
                Ordering::Unordered | Ordering::Total | Ordering::PerKey => {}
            }
        }
        let sharing = sharing.map(Sharing::as_str);
        let delivery = delivery.map(Delivery::as_str);
        let ordering = ordering.map(Ordering::as_str);
        assert_eq!(listed("concurrency"), sharing);
        assert_eq!(listed("delivery"), delivery);
        assert_eq!(listed("ordering"), ordering);
        for v in sharing {
            assert_eq!(Sharing::parse(v).map(Sharing::as_str), Some(v));
        }
        for v in delivery {
            assert_eq!(Delivery::parse(v).map(Delivery::as_str), Some(v));
        }
        for v in ordering {
            assert_eq!(Ordering::parse(v).map(Ordering::as_str), Some(v));
        }
        assert_eq!(listed("unimplemented"), ["info", "warning", "error"]);
    }
}
