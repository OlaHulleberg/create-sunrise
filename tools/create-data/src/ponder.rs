//! `create-data ponder`: runs the storyboards of Create's Ponder scenes (MIT Java,
//! `infrastructure/ponder`) on a small interpreter and writes what they ask for, step by step, as
//! the engine's scene programs. A call it doesn't know stops a scene; one of [`SHIPPED`] must not.

use create_engine::kinetics::Dir;
use create_engine::parts::StateInfo;
use create_engine::ponder::program::{
    Book, Button, Color, Datum, Input, Link, Pointing, Program, Step, Text, Words,
};
use create_engine::ponder::select::{Part, Selection};
use create_engine::ponder::{Point, Pos};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek};
use std::path::Path;
use std::rc::Rc;
use tree_sitter::{Node, Parser};

/// The scenes the mod ships: it plays each of their steps, and draws each of their blocks.
const SHIPPED: [&str; 20] = [
    "BeltScenes.beltConnector",
    "BeltScenes.directions",
    "ChainDriveScenes.adjustableChainGearshift",
    "ChainDriveScenes.chainDriveAsRelay",
    "KineticsScenes.clutch",
    "KineticsScenes.cogAsRelay",
    "KineticsScenes.cogsSpeedUp",
    "KineticsScenes.cogwheelsCanBeEncased",
    "KineticsScenes.creativeMotor",
    "KineticsScenes.gearbox",
    "KineticsScenes.gearshift",
    "KineticsScenes.handCrank",
    "KineticsScenes.largeCogAsRelay",
    "KineticsScenes.largeWaterWheel",
    "KineticsScenes.shaftAsRelay",
    "KineticsScenes.shaftsCanBeEncased",
    "KineticsScenes.speedometer",
    "KineticsScenes.stressometer",
    "KineticsScenes.valveHandle",
    "KineticsScenes.waterWheel",
];

const SOURCE: &str = "src/main/java/com/simibubi/create/infrastructure/ponder";

/// Every dye, as Minecraft orders them.
const DYES: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// What a scene can't go on for.
type Ran<T> = Result<T, String>;

fn no<T>(what: impl std::fmt::Display) -> Ran<T> {
    Err(what.to_string())
}

/// A lambda and the variables it sees.
#[derive(Clone)]
struct Lambda {
    node: Code,
    env: Env,
}

#[derive(Clone)]
enum V {
    Null,
    Bool(bool),
    Int(i64),
    Num(f64),
    Str(String),
    List(Rc<RefCell<Vec<V>>>),
    Point(Point),
    Pos(Pos),
    /// Shared, as Java's compound selections change where they are.
    Sel(Rc<RefCell<Selection>>),
    Bounds([f64; 6]),
    /// A class, a constant or an entry of a registry.
    Name(String),
    State(String, BTreeMap<String, String>),
    Stack(String),
    Object(usize),
    Link(Link),
    Lambda(Lambda),
    Scene,
    /// `scene.world()` and the like.
    Part(&'static str),
    Util,
    Select,
    Vector,
    Grid,
    /// The text or hint step that is being described.
    Window(usize),
    /// A block entity's data, or the block entity, in a lambda that changes it.
    Entity(Rc<RefCell<Vec<(String, Datum)>>>),
}

#[derive(Clone)]
struct Env {
    class: String,
    scopes: Vec<BTreeMap<String, V>>,
}

impl Env {
    fn new(class: &str) -> Env {
        Env {
            class: class.to_owned(),
            scopes: vec![BTreeMap::new()],
        }
    }

    fn set(&mut self, name: &str, v: V) {
        self.scopes.last_mut().unwrap().insert(name.to_owned(), v);
    }

    fn find(&mut self, name: &str) -> Option<&mut V> {
        self.scopes.iter_mut().rev().find_map(|s| s.get_mut(name))
    }

    /// The same with a scope of its own.
    fn inner(&self) -> Env {
        let mut env = self.clone();
        env.scopes.push(BTreeMap::new());
        env
    }

    /// Takes the variables back from a scope inside this one.
    fn leave(&mut self, mut inner: Env) {
        inner.scopes.truncate(self.scopes.len());
        self.scopes = inner.scopes;
    }
}

enum Flow {
    Next,
    Break,
    Continue,
    Return(V),
}

type Code = Node<'static>;

fn field(n: Code, name: &str) -> Ran<Code> {
    n.child_by_field_name(name)
        .map_or_else(|| no(format!("no {name} in a {}", n.kind())), Ok)
}

fn named(n: Code) -> Vec<Code> {
    (0..n.named_child_count() as u32)
        .filter_map(|i| n.named_child(i))
        .filter(|c| !c.is_extra())
        .collect()
}

/// Create's Ponder Java, parsed: its methods by class and name.
struct Source {
    code: &'static str,
    methods: BTreeMap<(String, String), Vec<Code>>,
}

impl Source {
    /// The files are read as one; what is read lives as long as the tool.
    fn read(code: String) -> Ran<Source> {
        let code: &'static str = code.leak();
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_java::LANGUAGE.into())
            .map_err(|e| e.to_string())?;
        let tree = parser.parse(code, None).ok_or("can't parse")?;
        let root = Box::leak(Box::new(tree)).root_node();
        if root.has_error() {
            return no("Create's Ponder scenes don't parse as Java");
        }
        let mut methods: BTreeMap<_, Vec<Code>> = BTreeMap::new();
        let mut classes: Vec<Code> = named(root);
        while let Some(c) = classes.pop() {
            if c.kind() != "class_declaration" {
                continue;
            }
            let class = &code[field(c, "name")?.byte_range()];
            for m in named(field(c, "body")?) {
                if m.kind() == "method_declaration" {
                    let name = &code[field(m, "name")?.byte_range()];
                    let key = (class.to_owned(), name.to_owned());
                    methods.entry(key).or_default().push(m);
                }
                classes.push(m);
            }
        }
        Ok(Source { code, methods })
    }

    fn text(&self, n: Code) -> &'static str {
        &self.code[n.byte_range()]
    }
}

/// A scene while it is run.
struct Run<'a> {
    source: &'a Source,
    program: Program,
    /// The selection a step has, which may still change.
    selections: Vec<(usize, Rc<RefCell<Selection>>)>,
    links: Link,
    objects: usize,
    texts: u32,
    /// The English of its title and texts.
    english: BTreeMap<String, String>,
}

fn round(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

fn constant(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

fn dir(v: &V) -> Ran<Dir> {
    let V::Name(name) = v else {
        return no("no direction");
    };
    let all = ["DOWN", "UP", "NORTH", "SOUTH", "WEST", "EAST"];
    let at = all
        .iter()
        .position(|d| name.strip_prefix("Direction.") == Some(d));
    at.map_or_else(|| no(format!("direction {name}")), |i| Ok(Dir::ALL[i]))
}

fn dir_name(d: Dir) -> V {
    V::Name(
        format!("Direction.{d:?}")
            .to_uppercase()
            .replace("DIRECTION", "Direction"),
    )
}

/// The id a field of Create's or Minecraft's registries stands for.
fn id(name: &str) -> Ran<String> {
    let (class, field) = name.split_once('.').unwrap_or(("", name));
    let space = match class {
        "AllBlocks" | "AllItems" => "create",
        "Blocks" | "Items" => "minecraft",
        _ => return no(format!("the id of {name}")),
    };
    Ok(match field.split_once('[') {
        Some((all, one)) => {
            let one = one.trim_end_matches(']').to_lowercase();
            match all {
                "DYED_VALVE_HANDLES" => format!("{space}:{one}_valve_handle"),
                _ => return no(format!("the id of {name}")),
            }
        }
        None => format!("{space}:{}", field.to_lowercase()),
    })
}

/// A state property by the constant that names it.
fn property(v: &V) -> Ran<&'static str> {
    let V::Name(name) = v else {
        return no("no property");
    };
    Ok(match constant(name) {
        "AXIS" | "HORIZONTAL_AXIS" => "axis",
        "FACING" | "HORIZONTAL_FACING" => "facing",
        "POWERED" => "powered",
        "POWERING" => "powering",
        "LIT" => "lit",
        "TOP_SHAFT" => "top_shaft",
        "BOTTOM_SHAFT" => "bottom_shaft",
        "CASING" => "casing",
        "PART" => "part",
        "POWER" => "power",
        "HEAT_LEVEL" => "blaze",
        "LEVEL" => "level",
        "EXTRACTING" => "extracting",
        "WATERLOGGED" => "waterlogged",
        _ => return no(format!("property {name}")),
    })
}

fn word(v: &V) -> Ran<String> {
    match v {
        V::Bool(b) => Ok(b.to_string()),
        V::Int(i) => Ok(i.to_string()),
        V::Name(n) => Ok(constant(n).to_lowercase()),
        _ => no("a property's value"),
    }
}

/// A block as its registry makes it, with the properties Create's blocks have at first.
fn state(name: &str) -> Ran<V> {
    let id = id(name)?;
    let Some(own) = id.strip_prefix("create:") else {
        return Ok(V::State(id, BTreeMap::new()));
    };
    let Some(first) = crate::blocks::runtime_defaults().get(own) else {
        return no(format!("the block {name}"));
    };
    let word = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let first = first.iter().map(|(k, v)| (k.clone(), word(v))).collect();
    Ok(V::State(id, first))
}

fn state_text(block: &str, properties: &BTreeMap<String, String>) -> String {
    if properties.is_empty() {
        return block.to_owned();
    }
    let all: Vec<String> = properties.iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("{block}[{}]", all.join(","))
}

impl V {
    fn num(&self) -> Ran<f64> {
        match self {
            V::Int(i) => Ok(*i as f64),
            V::Num(n) => Ok(*n),
            _ => no("no number"),
        }
    }

    fn int(&self) -> Ran<i32> {
        match self {
            V::Int(i) => i32::try_from(*i).or_else(|_| no("a large number")),
            _ => no("no whole number"),
        }
    }

    fn ticks(&self) -> Ran<u32> {
        self.int()?.try_into().or_else(|_| no("a negative time"))
    }

    fn bool(&self) -> Ran<bool> {
        match self {
            V::Bool(b) => Ok(*b),
            _ => no("no truth"),
        }
    }

    fn pos(&self) -> Ran<Pos> {
        match self {
            V::Pos(p) => Ok(*p),
            _ => no("no position"),
        }
    }

    /// Rounded, as Java's floats aren't the numbers that are meant.
    fn point(&self) -> Ran<Point> {
        match self {
            V::Point(p) => Ok(p.map(round)),
            _ => no("no point"),
        }
    }

    fn sel(&self) -> Ran<Rc<RefCell<Selection>>> {
        match self {
            V::Sel(s) => Ok(Rc::clone(s)),
            _ => no("no selection"),
        }
    }

    fn link(&self) -> Ran<Link> {
        match self {
            V::Link(l) => Ok(*l),
            _ => no("no link"),
        }
    }

    fn color(&self) -> Ran<Color> {
        let V::Name(name) = self else {
            return no("no colour");
        };
        Ok(match constant(name) {
            "WHITE" => Color::White,
            "BLACK" => Color::Black,
            "RED" => Color::Red,
            "GREEN" => Color::Green,
            "BLUE" => Color::Blue,
            "SLOW" => Color::Slow,
            "MEDIUM" => Color::Medium,
            "FAST" => Color::Fast,
            "INPUT" => Color::Input,
            "OUTPUT" => Color::Output,
            _ => return no(format!("colour {name}")),
        })
    }

    fn same(&self, other: &V) -> Ran<bool> {
        Ok(match (self, other) {
            (V::Int(_) | V::Num(_), V::Int(_) | V::Num(_)) => self.num()? == other.num()?,
            (V::Bool(a), V::Bool(b)) => a == b,
            (V::Name(a), V::Name(b)) => a == b,
            (V::Pos(a), V::Pos(b)) => a == b,
            (V::Null, V::Null) => true,
            (V::Null, _) | (_, V::Null) => false,
            _ => return no("whether two things are the same"),
        })
    }

    fn list(&self) -> Ran<Vec<V>> {
        match self {
            V::List(l) => Ok(l.borrow().clone()),
            _ => no("no list"),
        }
    }
}

fn whole(part: Part) -> V {
    V::Sel(Rc::new(RefCell::new(Selection(vec![part]))))
}

fn joined(to: &Selection, other: &Selection, taken: bool) -> Ran<Selection> {
    if other.0.iter().any(|p| p.taken) {
        return no("a selection within another");
    }
    let parts = other.0.iter().map(|p| Part { taken, ..*p });
    Ok(Selection(to.0.iter().copied().chain(parts).collect()))
}

fn stepped(p: Pos, d: Dir, by: i32) -> Pos {
    let o = d.offset();
    std::array::from_fn(|i| p[i] + o[i] * by)
}

/// `blockSurface`.
fn surface(p: Pos, d: Dir, margin: f64) -> Point {
    let o = d.offset();
    std::array::from_fn(|i| f64::from(p[i]) + 0.5 + f64::from(o[i]) * (0.5 + margin))
}

fn three(a: &[V]) -> Ran<Point> {
    match a {
        [V::Point(p)] => Ok(*p),
        [V::Pos(p)] => Ok(p.map(f64::from)),
        [x, y, z] => Ok([x.num()?, y.num()?, z.num()?]),
        _ => no("three numbers"),
    }
}

fn three_ints(a: &[V]) -> Ran<Pos> {
    match a {
        [V::Pos(p)] => Ok(*p),
        [x, y, z] => Ok([x.int()?, y.int()?, z.int()?]),
        _ => no("three whole numbers"),
    }
}

impl Run<'_> {
    fn text(&self, n: Code) -> &'static str {
        self.source.text(n)
    }

    fn push(&mut self, step: Step) {
        self.program.steps.push(step);
    }

    /// A step that is about `what`, which is written once the scene has run.
    fn about(&mut self, what: &Rc<RefCell<Selection>>, step: impl FnOnce(Selection) -> Step) {
        let at = self.program.steps.len();
        self.selections.push((at, Rc::clone(what)));
        self.push(step(Selection::default()));
    }

    fn new_link(&mut self) -> Link {
        self.links += 1;
        self.links
    }

    fn call(&mut self, class: &str, name: &str, args: Vec<V>) -> Ran<V> {
        let key = (class.to_owned(), name.to_owned());
        let of = |m: &Code| -> Ran<Vec<Code>> { Ok(named(field(*m, "parameters")?)) };
        for m in self.source.methods.get(&key).cloned().unwrap_or_default() {
            let parameters = of(&m)?;
            if parameters.len() != args.len() {
                continue;
            }
            let mut env = Env::new(class);
            for (p, v) in parameters.into_iter().zip(args) {
                env.set(self.text(field(p, "name")?), v);
            }
            return Ok(match self.statement(field(m, "body")?, &mut env)? {
                Flow::Return(v) => v,
                _ => V::Null,
            });
        }
        no(format!("the method {class}.{name}"))
    }

    /// Runs a lambda of one parameter.
    fn apply(&mut self, lambda: &Lambda, v: V) -> Ran<V> {
        let mut env = lambda.env.inner();
        let parameter = field(lambda.node, "parameters")?;
        env.set(self.text(parameter), v);
        let body = field(lambda.node, "body")?;
        if body.kind() != "block" {
            return self.value(body, &mut env);
        }
        Ok(match self.statement(body, &mut env)? {
            Flow::Return(v) => v,
            _ => V::Null,
        })
    }

    fn statement(&mut self, n: Code, env: &mut Env) -> Ran<Flow> {
        match n.kind() {
            "block" => {
                let mut inner = env.inner();
                let mut flow = Flow::Next;
                for s in named(n) {
                    flow = self.statement(s, &mut inner)?;
                    if !matches!(flow, Flow::Next) {
                        break;
                    }
                }
                env.leave(inner);
                return Ok(flow);
            }
            "local_variable_declaration" => {
                for d in named(n)
                    .into_iter()
                    .filter(|d| d.kind() == "variable_declarator")
                {
                    let v = match d.child_by_field_name("value") {
                        Some(v) => self.value(v, env)?,
                        None => V::Null,
                    };
                    env.set(self.text(field(d, "name")?), v);
                }
            }
            "expression_statement" => {
                self.value(named(n)[0], env)?;
            }
            "return_statement" => {
                return Ok(Flow::Return(match named(n).first() {
                    Some(v) => self.value(*v, env)?,
                    None => V::Null,
                }));
            }
            "break_statement" => return Ok(Flow::Break),
            "continue_statement" => return Ok(Flow::Continue),
            "if_statement" => {
                let yes = self.value(field(n, "condition")?, env)?.bool()?;
                let part = if yes { "consequence" } else { "alternative" };
                if let Some(s) = n.child_by_field_name(part) {
                    return self.statement(s, env);
                }
            }
            "for_statement" => return self.for_loop(n, env),
            "enhanced_for_statement" => {
                let name = self.text(field(n, "name")?);
                for v in self.value(field(n, "value")?, env)?.list()? {
                    let mut inner = env.inner();
                    inner.set(name, v);
                    let flow = self.statement(field(n, "body")?, &mut inner)?;
                    env.leave(inner);
                    match flow {
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                        _ => {}
                    }
                }
            }
            kind => return no(format!("a {kind}")),
        }
        Ok(Flow::Next)
    }

    fn for_loop(&mut self, n: Code, env: &mut Env) -> Ran<Flow> {
        let mut inner = env.inner();
        if let Some(first) = n.child_by_field_name("init") {
            self.statement(first, &mut inner)?;
        }
        let mut out = Flow::Next;
        while self.value(field(n, "condition")?, &mut inner)?.bool()? {
            match self.statement(field(n, "body")?, &mut inner)? {
                Flow::Break => break,
                Flow::Return(v) => {
                    out = Flow::Return(v);
                    break;
                }
                _ => {}
            }
            self.value(field(n, "update")?, &mut inner)?;
        }
        env.leave(inner);
        Ok(out)
    }

    fn values(&mut self, n: Code, env: &mut Env) -> Ran<Vec<V>> {
        named(n).into_iter().map(|a| self.value(a, env)).collect()
    }

    fn value(&mut self, n: Code, env: &mut Env) -> Ran<V> {
        let code = self.text(n);
        Ok(match n.kind() {
            "parenthesized_expression" => self.value(named(n)[0], env)?,
            "decimal_integer_literal" => V::Int(code.parse().map_err(|_| code)?),
            "decimal_floating_point_literal" => {
                let digits = code.trim_end_matches(['f', 'F', 'd', 'D']);
                V::Num(digits.parse().map_err(|_| code)?)
            }
            "string_literal" => {
                V::Str(serde_json::from_str(code).map_err(|e| format!("{code}: {e}"))?)
            }
            "true" | "false" => V::Bool(code == "true"),
            "null_literal" | "class_literal" => V::Null,
            "identifier" => match env.find(code) {
                Some(v) => v.clone(),
                None if code.starts_with(char::is_uppercase) => V::Name(code.to_owned()),
                None => return no(format!("the name {code}")),
            },
            "field_access" => {
                let of = self.value(field(n, "object")?, env)?;
                let name = self.text(field(n, "field")?);
                match (&of, name) {
                    (V::Point(p), "x") => V::Num(p[0]),
                    (V::Point(p), "y") => V::Num(p[1]),
                    (V::Point(p), "z") => V::Num(p[2]),
                    (V::Name(c), "ZERO") if c == "Vec3" => V::Point([0.0; 3]),
                    (V::Name(c), "ZERO") if c == "BlockPos" => V::Pos([0; 3]),
                    // `Direction.Axis.X` and `Axis.X` are one.
                    (V::Name(c), "Axis") if c == "Direction" => V::Name("Axis".into()),
                    (V::Name(c), _) => V::Name(format!("{c}.{name}")),
                    _ => return no(format!("the field {name}")),
                }
            }
            "cast_expression" => {
                let v = self.value(field(n, "value")?, env)?;
                match self.text(field(n, "type")?) {
                    "int" => V::Int(v.num()? as i64),
                    _ => v,
                }
            }
            "unary_expression" => {
                let v = self.value(field(n, "operand")?, env)?;
                match (self.text(field(n, "operator")?), v) {
                    ("-", V::Int(i)) => V::Int(-i),
                    ("-", V::Num(f)) => V::Num(-f),
                    ("!", V::Bool(b)) => V::Bool(!b),
                    (o, _) => return no(format!("the operator {o}")),
                }
            }
            "update_expression" => {
                let name = self.text(named(n)[0]);
                let by = if code.contains("++") { 1 } else { -1 };
                match env.find(name) {
                    Some(V::Int(i)) => {
                        let before = *i;
                        *i += by;
                        V::Int(before)
                    }
                    _ => return no(code),
                }
            }
            "binary_expression" => {
                let a = self.value(field(n, "left")?, env)?;
                let o = self.text(field(n, "operator")?);
                match (o, &a) {
                    ("&&", V::Bool(false)) | ("||", V::Bool(true)) => return Ok(a),
                    _ => {}
                }
                let b = self.value(field(n, "right")?, env)?;
                operate(o, &a, &b)?
            }
            "ternary_expression" => {
                let yes = self.value(field(n, "condition")?, env)?.bool()?;
                let part = if yes { "consequence" } else { "alternative" };
                self.value(field(n, part)?, env)?
            }
            "assignment_expression" => {
                let name = self.text(field(n, "left")?);
                let mut v = self.value(field(n, "right")?, env)?;
                let o = self.text(field(n, "operator")?).trim_end_matches('=');
                let Some(to) = env.find(name) else {
                    return no(code);
                };
                if !o.is_empty() {
                    v = operate(o, to, &v)?;
                }
                *to = v.clone();
                v
            }
            "array_creation_expression" => self.value(field(n, "value")?, env)?,
            "array_initializer" => V::List(Rc::new(RefCell::new(self.values(n, env)?))),
            "lambda_expression" => V::Lambda(Lambda {
                node: n,
                env: env.clone(),
            }),
            "object_creation_expression" => {
                let args = self.values(field(n, "arguments")?, env)?;
                self.create(self.text(field(n, "type")?), args)?
            }
            "method_invocation" => {
                let name = self.text(field(n, "name")?);
                let args = field(n, "arguments")?;
                let Some(of) = n.child_by_field_name("object") else {
                    let args = self.values(args, env)?;
                    return self.call(&env.class.clone(), name, args);
                };
                let of = self.value(of, env)?;
                let args = self.values(args, env)?;
                self.method(of, name, &args)?
            }
            kind => return no(format!("a {kind}")),
        })
    }

    fn create(&mut self, class: &str, a: Vec<V>) -> Ran<V> {
        Ok(match (class, a.as_slice()) {
            ("CreateSceneBuilder", [scene]) => scene.clone(),
            ("Object", []) => {
                self.objects += 1;
                V::Object(self.objects)
            }
            ("ItemStack", [V::Name(item), ..]) => V::Stack(id(item)?),
            ("BlockPos" | "Vec3i", a) => V::Pos(three_ints(a)?),
            ("Vec3", a) => V::Point(three(a)?),
            ("AABB", [V::Pos(p)]) => V::Bounds(std::array::from_fn(|i| {
                f64::from(p[i % 3]) + if i < 3 { 0.0 } else { 1.0 }
            })),
            ("AABB", [V::Point(a), V::Point(b)]) => V::Bounds(std::array::from_fn(|i| match i {
                0..3 => a[i].min(b[i]),
                _ => a[i - 3].max(b[i - 3]),
            })),
            _ => return no(format!("new {class}")),
        })
    }

    fn method(&mut self, of: V, name: &str, a: &[V]) -> Ran<V> {
        let unknown = |of: &str| no(format!("{of}.{name}"));
        Ok(match (of, name, a) {
            (V::Scene, "world" | "overlay" | "effects" | "special", []) => V::Part(match name {
                "world" => "world",
                "overlay" => "overlay",
                "effects" => "effects",
                _ => "special",
            }),
            (V::Scene, ..) => self.scene(name, a)?,
            (V::Part("world"), ..) => self.world(name, a)?,
            (V::Part("overlay"), ..) => self.overlay(name, a)?,
            (V::Part("effects"), ..) => self.effects(name, a)?,
            (V::Part(part), ..) => return unknown(part),
            (V::Window(at), ..) => self.window(at, name, a)?,

            (V::Util, "select", []) => V::Select,
            (V::Util, "vector", []) => V::Vector,
            (V::Util, "grid", []) => V::Grid,
            (V::Grid, "at", a) => V::Pos(three_ints(a)?),
            (V::Vector, "of", a) => V::Point(three(a)?),
            (V::Vector, "centerOf", a) => V::Point(three_ints(a)?.map(|v| f64::from(v) + 0.5)),
            (V::Vector, "topOf", a) => V::Point(surface(three_ints(a)?, Dir::Up, 0.0)),
            (V::Vector, "blockSurface", [p, d]) => V::Point(surface(p.pos()?, dir(d)?, 0.0)),
            (V::Vector, "blockSurface", [p, d, m]) => {
                V::Point(surface(p.pos()?, dir(d)?, m.num()?))
            }
            (V::Select, ..) => select(name, a)?,

            (V::Sel(s), "copy", []) => V::Sel(Rc::new(RefCell::new(s.borrow().clone()))),
            (V::Sel(s), "add" | "substract", [other]) => {
                let more = joined(&s.borrow(), &other.sel()?.borrow(), name != "add")?;
                // Java keeps one box as it is, and changes what is more than one.
                if s.borrow().0.len() > 1 {
                    *s.borrow_mut() = more;
                    V::Sel(s)
                } else {
                    V::Sel(Rc::new(RefCell::new(more)))
                }
            }

            (V::Pos(p), "above" | "below" | "north" | "south" | "west" | "east", a) => {
                let d = match name {
                    "above" => Dir::Up,
                    "below" => Dir::Down,
                    "north" => Dir::North,
                    "south" => Dir::South,
                    "west" => Dir::West,
                    _ => Dir::East,
                };
                V::Pos(stepped(p, d, a.first().map_or(Ok(1), V::int)?))
            }
            (V::Pos(p), "relative", [d]) => V::Pos(stepped(p, dir(d)?, 1)),
            (V::Pos(p), "relative", [d, by]) => V::Pos(stepped(p, dir(d)?, by.int()?)),
            (V::Pos(p), "offset", a) => {
                let by = three_ints(a)?;
                V::Pos(std::array::from_fn(|i| p[i] + by[i]))
            }
            (V::Pos(p), "getX", []) => V::Int(p[0].into()),
            (V::Pos(p), "getY", []) => V::Int(p[1].into()),
            (V::Pos(p), "getZ", []) => V::Int(p[2].into()),

            (V::Point(p), "add", a) => {
                let by = three(a)?;
                V::Point(std::array::from_fn(|i| p[i] + by[i]))
            }
            (V::Point(p), "subtract", a) => {
                let by = three(a)?;
                V::Point(std::array::from_fn(|i| p[i] - by[i]))
            }
            (V::Point(p), "scale", [by]) => {
                let by = by.num()?;
                V::Point(p.map(|v| v * by))
            }

            (V::Bounds(b), "inflate" | "deflate", a) => {
                let by = match a {
                    [one] => [one.num()?; 3],
                    a => three(a)?,
                };
                let sign = if name == "inflate" { 1.0 } else { -1.0 };
                V::Bounds(std::array::from_fn(|i| {
                    b[i] + by[i % 3] * if i < 3 { -sign } else { sign }
                }))
            }
            (V::Bounds(b), "move", a) => {
                let by = three(a)?;
                V::Bounds(std::array::from_fn(|i| b[i] + by[i % 3]))
            }
            (V::Bounds(b), "contract" | "expandTowards", a) => {
                let sign = if name == "contract" { -1.0 } else { 1.0 };
                let by = three(a)?;
                V::Bounds(std::array::from_fn(|i| match i {
                    0..3 => b[i] + sign * by[i].min(0.0),
                    _ => b[i] + sign * by[i - 3].max(0.0),
                }))
            }
            (V::Bounds(b), "bounds", []) => V::Bounds(b),

            (V::State(block, mut all), "setValue", [p, v]) => {
                let p = property(p)?;
                if !all.contains_key(p) && block.starts_with("create:") {
                    return no(format!("{p} of {block}"));
                }
                all.insert(p.to_owned(), word(v)?);
                V::State(block, all)
            }
            (V::State(block, all), "getShape", [V::Null, V::Null]) => shape(&block, &all)?,
            (V::Stack(item), "copy", []) => V::Stack(item),

            (V::List(l), "get", [at]) => {
                let at = at.int()? as usize;
                l.borrow().get(at).cloned().ok_or("past a list's end")?
            }
            (V::List(l), "size", []) => V::Int(l.borrow().len() as i64),

            (V::Entity(log), "putFloat" | "putInt", [V::Str(key), v]) => {
                let v = Datum::Number(v.num()? as f32);
                log.borrow_mut().push((key.clone(), v));
                V::Null
            }
            (V::Entity(log), "applyMaterialIfValid", [V::Stack(item)]) => {
                let v = Datum::Word(item.clone());
                log.borrow_mut().push(("Material".into(), v));
                V::Null
            }
            (V::Name(c), "writeEnum", [V::Entity(log), V::Str(key), V::Name(v)])
                if c == "NBTHelper" =>
            {
                let v = Datum::Word(constant(v).to_owned());
                log.borrow_mut().push((key.clone(), v));
                V::Null
            }

            (V::Name(c), "getDefaultState" | "defaultBlockState", []) => state(&c)?,
            (V::Name(c), "asStack" | "getDefaultInstance", _) => V::Stack(id(&c)?),
            (V::Name(c), "get", []) => V::Name(c),
            (V::Name(c), "get", [V::Name(one)]) => V::Name(format!("{c}[{}]", constant(one))),
            (V::Name(c), "getOpposite", []) => dir_name(dir(&V::Name(c))?.opposite()),
            (V::Name(c), "of", a) if c == "List" || c == "ImmutableList" => {
                V::List(Rc::new(RefCell::new(a.to_vec())))
            }
            (V::Name(c), "max" | "min", [x, y]) if c == "Math" => {
                let first = (x.num()? > y.num()?) == (name == "max");
                if first { x.clone() } else { y.clone() }
            }
            (V::Name(c), ..) => {
                let key = (c.clone(), name.to_owned());
                if !self.source.methods.contains_key(&key) {
                    return unknown(&c);
                }
                self.call(&c, name, a.to_vec())?
            }
            _ => return unknown("something"),
        })
    }

    fn scene(&mut self, name: &str, a: &[V]) -> Ran<V> {
        match (name, a) {
            ("title", [V::Str(id), V::Str(title)]) => {
                self.program.id.clone_from(id);
                self.english.insert("header".into(), title.clone());
            }
            ("configureBasePlate", [x, z, size]) => {
                self.program.plate = [x.int()?, z.int()?, size.int()?];
            }
            ("setSceneOffsetY", [y]) => self.program.lift = y.num()? as f32,
            ("showBasePlate", []) => {
                let [x, z, size] = self.program.plate;
                let plate = Part::between([x, 0, z], [x + size - 1, 0, z + size - 1]);
                return self.world("showSection", &[whole(plate), dir_name(Dir::Up)]);
            }
            ("idle", [t]) => self.push(Step::Idle(t.ticks()?)),
            ("idleSeconds", [t]) => self.push(Step::Idle(t.ticks()? * 20)),
            ("rotateCameraY", [by]) => self.push(Step::Camera(by.num()? as f32)),
            ("addKeyframe", []) => self.push(Step::Keyframe { late: false }),
            ("addLazyKeyframe", []) => self.push(Step::Keyframe { late: true }),
            ("markAsFinished", []) => self.push(Step::Finish),
            _ => return no(format!("scene.{name}")),
        }
        Ok(V::Null)
    }

    fn world(&mut self, name: &str, a: &[V]) -> Ran<V> {
        match (name, a) {
            ("showSection", [what, from]) => {
                let from = dir(from)?;
                self.about(&what.sel()?, |what| Step::Show {
                    what,
                    from,
                    link: None,
                });
            }
            ("showIndependentSection", [what, from]) => {
                let from = dir(from)?;
                let link = self.new_link();
                self.about(&what.sel()?, |what| Step::Show {
                    what,
                    from,
                    link: Some(link),
                });
                return Ok(V::Link(link));
            }
            ("makeSectionIndependent", [what]) => {
                let link = self.new_link();
                self.about(&what.sel()?, |what| Step::Free { what, link });
                return Ok(V::Link(link));
            }
            ("hideSection", [what, to]) => {
                let to = dir(to)?;
                self.about(&what.sel()?, |what| Step::Hide { what, to });
            }
            ("hideIndependentSection", [link, to]) => {
                let (link, to) = (link.link()?, dir(to)?);
                self.push(Step::HideLink { link, to });
            }
            ("moveSection", [link, by, ticks]) => {
                let (link, by, ticks) = (link.link()?, by.point()?, ticks.ticks()?);
                self.push(Step::Move { link, by, ticks });
            }
            ("rotateSection", [link, x, y, z, ticks]) => {
                let (link, ticks) = (link.link()?, ticks.ticks()?);
                let by = [x.num()?, y.num()?, z.num()?].map(round);
                self.push(Step::Turn { link, by, ticks });
            }
            ("setBlock" | "setBlocks" | "replaceBlocks", [what, state, debris]) => {
                let V::State(block, all) = state else {
                    return no("no state");
                };
                let (state, debris) = (state_text(block, all), debris.bool()?);
                let over = name == "replaceBlocks";
                self.about(&at_or_all(what)?, |what| Step::Put {
                    what,
                    state,
                    over,
                    debris,
                });
            }
            ("modifyBlock" | "modifyBlocks", [what, V::Lambda(to), debris]) => {
                let (what, debris) = (at_or_all(what)?, debris.bool()?);
                let to = self.apply(to, V::State(String::new(), BTreeMap::new()))?;
                let V::State(block, all) = to else {
                    return no("no state");
                };
                self.about(&what, |what| {
                    if block.is_empty() {
                        let properties = all.into_iter().collect();
                        Step::Change {
                            what,
                            properties,
                            debris,
                        }
                    } else {
                        Step::Put {
                            what,
                            state: state_text(&block, &all),
                            over: true,
                            debris,
                        }
                    }
                });
            }
            ("cycleBlockProperty", [at, p]) => {
                let p = property(p)?;
                if !["top_shaft", "bottom_shaft", "powered", "lit"].contains(&p) {
                    return no(format!("the next {p}"));
                }
                let property = p.to_owned();
                self.about(&at_or_all(at)?, |what| Step::Flip { what, property });
            }
            ("toggleRedstonePower", [what]) => {
                self.about(&what.sel()?, |what| Step::Power { what });
            }
            ("setKineticSpeed", [what, by]) => {
                let by = by.num()? as f32;
                self.about(&what.sel()?, |what| Step::Speed {
                    what,
                    set: true,
                    by,
                });
            }
            ("multiplyKineticSpeed", [what, by]) => {
                let by = by.num()? as f32;
                self.about(&what.sel()?, |what| Step::Speed {
                    what,
                    set: false,
                    by,
                });
            }
            ("modifyKineticSpeed", [what, V::Lambda(to)]) => {
                let mut of = |v: f64| self.apply(to, V::Num(v))?.num();
                let [none, one, two] = [of(0.0)?, of(1.0)?, of(2.0)?];
                let set = none == one && one == two;
                if !set && (none != 0.0 || two != 2.0 * one) {
                    return no("a speed that isn't a number of times the one before");
                }
                let by = one as f32;
                self.about(&what.sel()?, |what| Step::Speed { what, set, by });
            }
            ("modifyBlockEntity" | "modifyBlockEntityNBT", [what, _, V::Lambda(to), ..]) => {
                let what = at_or_all(what)?;
                let log = Rc::new(RefCell::new(Vec::new()));
                self.apply(to, V::Entity(Rc::clone(&log)))?;
                for (key, value) in log.take() {
                    self.about(&what, |what| Step::Data { what, key, value });
                }
            }
            ("rotateBearing", [at, by, ticks]) => {
                let (at, by, ticks) = (at.pos()?, by.num()? as f32, ticks.ticks()?);
                self.push(Step::Angle { at, by, ticks });
            }
            _ => return no(format!("world.{name}")),
        }
        Ok(V::Null)
    }

    fn overlay(&mut self, name: &str, a: &[V]) -> Ran<V> {
        match (name, a) {
            ("showText", [ticks]) => {
                let ticks = ticks.ticks()?;
                self.push(Step::Text(Text {
                    ticks,
                    words: Words::Own(0),
                    at: None,
                    near: false,
                    color: Color::White,
                }));
                return Ok(V::Window(self.program.steps.len() - 1));
            }
            ("showControls", [at, V::Name(pointing), ticks]) => {
                let pointing = match constant(pointing) {
                    "UP" => Pointing::Up,
                    "DOWN" => Pointing::Down,
                    "LEFT" => Pointing::Left,
                    _ => Pointing::Right,
                };
                let (at, ticks) = (at.point()?, ticks.ticks()?);
                self.push(Step::Input(Input {
                    ticks,
                    at,
                    pointing,
                    button: None,
                    held: None,
                    item: None,
                }));
                return Ok(V::Window(self.program.steps.len() - 1));
            }
            ("chaseBoundingBoxOutline", [color, slot, V::Bounds(bounds), ticks]) => {
                let listed = |v: &[f64]| {
                    let all: Vec<String> = v.iter().map(|v| round(*v).to_string()).collect();
                    all.join(",")
                };
                let slot = match slot {
                    V::Object(n) => format!("#{n}"),
                    V::Pos(p) => format!("@{}", listed(&p.map(f64::from))),
                    V::Point(p) => listed(p),
                    V::Bounds(b) => listed(b),
                    _ => return no("an outline's slot"),
                };
                let (color, ticks) = (color.color()?, ticks.ticks()?);
                self.push(Step::Box {
                    ticks,
                    slot,
                    bounds: bounds.map(round),
                    color,
                });
            }
            ("showLine", [color, from, to, ticks]) => {
                let (color, ticks) = (color.color()?, ticks.ticks()?);
                let (from, to) = (from.point()?, to.point()?);
                self.push(Step::Line {
                    ticks,
                    from,
                    to,
                    color,
                });
            }
            ("showFilterSlotInput", [at, side, ticks]) => {
                let side = dir(side)?.offset().map(f64::from);
                let at = three(std::slice::from_ref(at))?;
                let at = std::array::from_fn(|i| round(at[i] - side[i] * 3.0 / 128.0));
                let reach = side.map(|s| round((1.0 - s.abs()) * 11.0 / 128.0));
                let ticks = ticks.ticks()?;
                self.push(Step::ValueBox { ticks, at, reach });
            }
            _ => return no(format!("overlay.{name}")),
        }
        Ok(V::Null)
    }

    fn effects(&mut self, name: &str, a: &[V]) -> Ran<V> {
        let [at] = a else {
            return no(format!("effects.{name}"));
        };
        let at = at.pos()?;
        self.push(match name {
            "indicateRedstone" => Step::Dust { at, rgb: 0xFF_0000 },
            "indicateSuccess" => Step::Dust { at, rgb: 0x80_FFAA },
            "rotationSpeedIndicator" => Step::Ring {
                at,
                direction: false,
            },
            "rotationDirectionIndicator" => Step::Ring {
                at,
                direction: true,
            },
            _ => return no(format!("effects.{name}")),
        });
        Ok(V::Null)
    }

    /// What is said of a text or a hint.
    fn window(&mut self, at: usize, name: &str, a: &[V]) -> Ran<V> {
        if name == "attachKeyFrame" {
            self.push(Step::Keyframe { late: true });
            return Ok(V::Window(at));
        }
        match (&mut self.program.steps[at], name, a) {
            (Step::Text(t), "text", [V::Str(english)]) => {
                self.texts += 1;
                t.words = Words::Own(self.texts);
                let key = format!("text_{}", self.texts);
                self.english.insert(key, english.clone());
            }
            (Step::Text(t), "sharedText", [V::Str(key)]) => t.words = Words::Shared(key.clone()),
            (Step::Text(t), "pointAt", [p]) => t.at = Some(p.point()?),
            (Step::Text(t), "placeNearTarget", []) => t.near = true,
            (Step::Text(t), "colored", [c]) => t.color = c.color()?,
            (Step::Input(i), "rightClick", []) => i.button = Some(Button::Right),
            (Step::Input(i), "leftClick", []) => i.button = Some(Button::Left),
            (Step::Input(i), "scroll", []) => i.button = Some(Button::Scroll),
            (Step::Input(i), "whileSneaking", []) => i.held = Some("sneak_and".into()),
            (Step::Input(i), "whileCTRL", []) => i.held = Some("ctrl_and".into()),
            (Step::Input(i), "withItem", [V::Stack(item)]) => i.item = Some(item.clone()),
            _ => return no(format!("window.{name}")),
        }
        Ok(V::Window(at))
    }
}

fn at_or_all(v: &V) -> Ran<Rc<RefCell<Selection>>> {
    match v {
        V::Pos(p) => Ok(Rc::new(RefCell::new(Selection(vec![Part::between(
            *p, *p,
        )])))),
        v => v.sel(),
    }
}

fn operate(o: &str, a: &V, b: &V) -> Ran<V> {
    if let (V::Int(x), V::Int(y)) = (a, b) {
        let (x, y) = (*x, *y);
        return Ok(match o {
            "+" => V::Int(x + y),
            "-" => V::Int(x - y),
            "*" => V::Int(x * y),
            "/" if y != 0 => V::Int(x / y),
            "%" if y != 0 => V::Int(x % y),
            "<" => V::Bool(x < y),
            ">" => V::Bool(x > y),
            "<=" => V::Bool(x <= y),
            ">=" => V::Bool(x >= y),
            "==" => V::Bool(x == y),
            "!=" => V::Bool(x != y),
            _ => return no(format!("the operator {o}")),
        });
    }
    if let ("+", V::Str(a), V::Str(b)) = (o, a, b) {
        return Ok(V::Str(format!("{a}{b}")));
    }
    Ok(match o {
        "==" => V::Bool(a.same(b)?),
        "!=" => V::Bool(!a.same(b)?),
        "&&" | "||" => V::Bool(b.bool()?),
        "+" => V::Num(a.num()? + b.num()?),
        "-" => V::Num(a.num()? - b.num()?),
        "*" => V::Num(a.num()? * b.num()?),
        "/" => V::Num(a.num()? / b.num()?),
        "<" => V::Bool(a.num()? < b.num()?),
        ">" => V::Bool(a.num()? > b.num()?),
        _ => return no(format!("the operator {o}")),
    })
}

/// `util.select()`.
fn select(name: &str, a: &[V]) -> Ran<V> {
    let open = |min: [Option<i32>; 3], max: [Option<i32>; 3]| {
        whole(Part {
            taken: false,
            min,
            max,
        })
    };
    Ok(match (name, a) {
        ("everywhere", []) => open([None; 3], [None; 3]),
        ("position", a) => {
            let p = three_ints(a)?;
            whole(Part::between(p, p))
        }
        ("fromTo", [a, b]) => whole(Part::between(a.pos()?, b.pos()?)),
        ("fromTo", a) if a.len() == 6 => {
            whole(Part::between(three_ints(&a[..3])?, three_ints(&a[3..])?))
        }
        ("cuboid", [from, size]) => {
            let (from, size) = (from.pos()?, size.pos()?);
            whole(Part::between(
                from,
                std::array::from_fn(|i| from[i] + size[i]),
            ))
        }
        ("column", [x, z]) => {
            let (x, z) = (Some(x.int()?), Some(z.int()?));
            open([x, Some(1), z], [x, None, z])
        }
        ("layer", [y]) => {
            let y = Some(y.int()?);
            open([None, y, None], [None, y, None])
        }
        ("layersFrom", [y]) => open([None, Some(y.int()?), None], [None; 3]),
        ("layers", [y, high]) => {
            let (y, high) = (y.int()?, high.int()?);
            open([None, Some(y), None], [None, Some(y + high - 1), None])
        }
        _ => return no(format!("select.{name}")),
    })
}

/// A block's outline, as the engine has it.
fn shape(block: &str, properties: &BTreeMap<String, String>) -> Ran<V> {
    let info = StateInfo::read(properties.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let boxes = create_engine::Block::from_name(block.trim_start_matches("create:"))
        .and_then(|b| create_engine::shapes::colliders(b, &info));
    match boxes.as_deref() {
        Some([one]) => Ok(V::Bounds(*one)),
        _ => no(format!("the shape of {block}")),
    }
}

/// An item with the scenes it shows, or the scene a method plays.
struct Entry {
    items: Vec<String>,
    structure: String,
    /// `Class.method`.
    story: String,
}

/// `AllCreatePonderScenes.register`, in order.
fn entries(source: &Source) -> Ran<Vec<Entry>> {
    let key = ("AllCreatePonderScenes".to_owned(), "register".to_owned());
    let [register] = source.methods.get(&key).map_or(&[][..], Vec::as_slice) else {
        return no("AllCreatePonderScenes.register");
    };
    let mut out = Vec::new();
    for statement in named(field(*register, "body")?) {
        if statement.kind() != "expression_statement" {
            continue;
        }
        let mut calls = Vec::new();
        let mut at = named(statement)[0];
        while at.kind() == "method_invocation" {
            let name = source.text(field(at, "name")?);
            calls.push((name, named(field(at, "arguments")?)));
            at = field(at, "object")?;
        }
        let mut items = Vec::new();
        for (name, args) in calls.into_iter().rev() {
            let boards = match name {
                "forComponents" => {
                    items = components(source, &args)?;
                    continue;
                }
                "addStoryBoard" if items.is_empty() => {
                    items = components(source, &args[..1])?;
                    &args[1..]
                }
                "addStoryBoard" => &args[..],
                _ => return no(format!("{name} of a scene")),
            };
            out.push(Entry {
                items: items.clone(),
                structure: source.text(boards[0]).trim_matches('"').to_owned(),
                story: source.text(boards[1]).replace("::", "."),
            });
        }
    }
    Ok(out)
}

/// The items scenes are for. Those of a family that no shipped scene has are left out.
fn components(source: &Source, args: &[Code]) -> Ran<Vec<String>> {
    let mut out = Vec::new();
    for a in args {
        match source.text(*a) {
            "AllBlocks.DYED_VALVE_HANDLES.toArray()" => {
                out.extend(DYES.map(|dye| format!("create:{dye}_valve_handle")));
            }
            name if a.kind() == "field_access" => out.push(id(name)?),
            name => out.push(format!("?{}", name.replace(char::is_whitespace, ""))),
        }
    }
    Ok(out)
}

fn has_selection(step: &mut Step) -> Option<&mut Selection> {
    match step {
        Step::Show { what, .. }
        | Step::Free { what, .. }
        | Step::Hide { what, .. }
        | Step::Put { what, .. }
        | Step::Change { what, .. }
        | Step::Flip { what, .. }
        | Step::Power { what }
        | Step::Speed { what, .. }
        | Step::Data { what, .. } => Some(what),
        _ => None,
    }
}

/// A scene's steps and the English of its texts.
type Played = (Program, BTreeMap<String, String>);

fn play(source: &Source, entry: &Entry) -> Ran<Played> {
    let mut run = Run {
        source,
        program: Program {
            structure: entry.structure.clone(),
            ..Program::default()
        },
        selections: Vec::new(),
        links: 0,
        objects: 0,
        texts: 0,
        english: BTreeMap::new(),
    };
    let (class, method) = entry.story.split_once('.').ok_or("no class")?;
    run.call(class, method, vec![V::Scene, V::Util])?;
    for (at, what) in run.selections {
        if let Some(to) = has_selection(&mut run.program.steps[at]) {
            to.clone_from(&what.borrow());
        }
    }
    Ok((run.program, run.english))
}

/// The shipped scenes, and the items that show them.
fn shipped(entries: &[Entry], played: &BTreeMap<String, Ran<Played>>) -> Ran<Book> {
    let mut book = Book::default();
    let mut ids = BTreeMap::new();
    for story in SHIPPED {
        match played.get(story) {
            Some(Ok((program, _))) => {
                ids.insert(story, program.id.clone());
                book.scenes.push(program.clone());
            }
            Some(Err(e)) => return no(format!("{story}: {e}")),
            None => return no(format!("{story} isn't a scene of Create's")),
        }
    }
    for entry in entries {
        let Some(id) = ids.get(entry.story.as_str()) else {
            continue;
        };
        for item in &entry.items {
            if item.starts_with('?') {
                return no(format!("the items {item} of {}", entry.story));
            }
            match book.items.iter_mut().find(|(i, _)| i == item) {
                Some((_, all)) => all.push(id.clone()),
                None => book.items.push((item.clone(), vec![id.clone()])),
            }
        }
    }
    Ok(book)
}

/// What Ponder's own screen says, by its keys. Create's jar has Ponder's in it, whose texts are MIT.
const SAID: &[&str] = &[
    "key.categories.ponder",
    "key.ponder.ponder",
    "ponder.ponder.shared.ctrl_and",
    "ponder.ponder.shared.sneak_and",
    "ponder.ui.close",
    "ponder.ui.exit",
    "ponder.ui.hold_to_ponder",
    "ponder.ui.identify",
    "ponder.ui.identify_mode",
    "ponder.ui.next",
    "ponder.ui.next_up",
    "ponder.ui.pondering",
    "ponder.ui.previous",
    "ponder.ui.replay",
    "ponder.ui.slow_text",
    "ponder.ui.subject",
    "ponder.ui.think_back",
];

type Jar<R> = zip::ZipArchive<R>;

fn names<R: Read + Seek>(jar: &Jar<R>, start: &str) -> Vec<String> {
    let mut all: Vec<String> = jar.file_names().map(str::to_owned).collect();
    all.retain(|n| n.starts_with(start) && !n.ends_with('/'));
    all.sort();
    all
}

fn bytes<R: Read + Seek>(jar: &mut Jar<R>, name: &str) -> Result<Vec<u8>, String> {
    let mut all = Vec::new();
    let mut file = jar.by_name(name).map_err(|e| format!("{name}: {e}"))?;
    file.read_to_end(&mut all)
        .map_err(|e| format!("{name}: {e}"))?;
    Ok(all)
}

/// `lang` and a language, then its texts by their keys.
fn said(jar: &Path) -> Result<String, String> {
    const INNER: &str = "META-INF/jarjar/ponder-";
    let file = std::fs::File::open(jar).map_err(|e| format!("{}: {e}", jar.display()))?;
    let mut jar = Jar::new(file).map_err(|e| e.to_string())?;
    let inner = names(&jar, INNER)
        .pop()
        .ok_or("no Ponder in Create's jar")?;
    let inner = Cursor::new(bytes(&mut jar, &inner)?);
    let mut ponder = Jar::new(inner).map_err(|e| e.to_string())?;
    let mut out = String::new();
    for file in names(&ponder, "assets/ponder/lang/") {
        let name = Path::new(&file).file_stem().and_then(|s| s.to_str());
        let texts: BTreeMap<String, String> = serde_json::from_slice(&bytes(&mut ponder, &file)?)
            .map_err(|e| format!("{file}: {e}"))?;
        out += &format!("lang {}\n", name.unwrap_or_default());
        for key in SAID {
            if let Some(text) = texts.get(*key) {
                out += &format!("{key} {}\n", text.replace('\n', "\\n"));
            } else if name == Some("en_us") {
                return Err(format!("Ponder has no text {key}"));
            }
        }
    }
    Ok(out)
}

/// Writes the shipped scenes and the texts of Ponder's screen, and says which other scenes could be and what the
/// rest wait for.
pub fn generate(create: &Path, jar: &Path, out: &Path) -> Result<(), String> {
    let mut files = Vec::new();
    crate::java::collect(&create.join(SOURCE), &mut files);
    files.sort();
    let mut code = String::new();
    for file in &files {
        code += &std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
        code.push('\n');
    }
    let source = Source::read(code)?;
    let entries = entries(&source)?;
    let mut played: BTreeMap<String, Ran<Played>> = BTreeMap::new();
    for entry in &entries {
        if !played.contains_key(&entry.story) {
            played.insert(entry.story.clone(), play(&source, entry));
        }
    }
    for (story, program) in &played {
        match program {
            Ok(_) if SHIPPED.contains(&story.as_str()) => println!("shipped  {story}"),
            Ok(_) => println!("whole    {story}"),
            Err(e) => println!("not yet  {story}: {e}"),
        }
    }
    let text = shipped(&entries, &played)?.to_string();
    crate::write(
        &out.join("create/src/glue/ponder/scenes.txt"),
        text.as_bytes(),
    );
    crate::write(
        &out.join("create/src/glue/ponder/lang.txt"),
        said(jar)?.as_bytes(),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(body: &str) -> Ran<Played> {
        let source = Source::read(format!(
            "class S {{ static void a(SceneBuilder b, SceneBuildingUtil util) {{
                CreateSceneBuilder scene = new CreateSceneBuilder(b); {body}
            }}
            static void help(SceneBuilder scene, int ticks) {{ scene.idle(ticks * 2); }} }}"
        ))?;
        let entry = Entry {
            items: Vec::new(),
            structure: "some/where".into(),
            story: "S.a".into(),
        };
        play(&source, &entry)
    }

    fn steps(body: &str) -> String {
        let (program, _) = run(body).unwrap();
        let text: Vec<String> = program.steps.iter().map(Step::to_string).collect();
        text.join("\n")
    }

    #[test]
    fn a_story_becomes_its_steps() {
        let (program, english) = run(r#"
            scene.title("s", "A title");
            scene.configureBasePlate(1, 0, 5);
            scene.setSceneOffsetY(-1);
            scene.showBasePlate();
            BlockPos at = util.grid().at(2, 1, 3);
            for (int i = 2; i >= 1; i--) {
                if (i == 1) scene.rotateCameraY(70);
                scene.world().showSection(util.select().position(at.east(i)), Direction.DOWN);
            }
            scene.overlay().showText(1 + 1 * 9).text("Say " + "it").attachKeyFrame()
                .colored(PonderPalette.RED).pointAt(util.vector().topOf(at)).placeNearTarget();
            scene.overlay().showControls(util.vector().centerOf(at), Pointing.DOWN, 4).rightClick()
                .whileSneaking().withItem(AllItems.WRENCH.asStack());
            help(scene, 3);
            scene.markAsFinished();
        "#)
        .unwrap();
        assert_eq!(
            program.to_string(),
            "scene s some/where\nplate 1,0,5\nlift -1\nshow 1,0,0..5,0,4 up\nshow 4,1,3 down\n\
             camera 70\nshow 3,1,3 down\ntext 10 1 at=2.5,2,3.5 near color=red\nkeyframe late\n\
             input 4 2.5,1.5,3.5 down button=right held=sneak_and item=create:wrench\nidle 6\nfinish\n"
        );
        assert_eq!(
            (english["header"].as_str(), english["text_1"].as_str()),
            ("A title", "Say it")
        );
    }

    #[test]
    fn blocks_and_their_data_are_changed_as_the_lambdas_say() {
        let text = steps(
            r#"
            Selection all = util.select().layer(1);
            BlockPos at = util.grid().at(1, 1, 1);
            scene.world().modifyKineticSpeed(all, f -> -.5f * f);
            scene.world().modifyKineticSpeed(all, f -> 8f);
            scene.world().modifyBlock(at, s -> s.setValue(GaugeBlock.FACING, Direction.UP), true);
            scene.world().modifyBlock(at, s -> AllBlocks.CLUTCH.getDefaultState()
                .setValue(ClutchBlock.AXIS, Axis.Z), false);
            scene.world().modifyBlockEntityNBT(all, X.class, nbt -> nbt.putFloat("Value", .5f));
            scene.world().modifyBlockEntityNBT(all, X.class,
                nbt -> NBTHelper.writeEnum(nbt, "Dye", DyeColor.BLUE));
            scene.world().cycleBlockProperty(at, EncasedCogwheelBlock.TOP_SHAFT);
        "#,
        );
        assert_eq!(
            text,
            "speed *,1,*..*,1,* *-0.5\nspeed *,1,*..*,1,* =8\nchange 1,1,1 facing=up debris\n\
             put 1,1,1 create:clutch[axis=z,powered=false] over\ndata *,1,*..*,1,* Value 0.5\n\
             data *,1,*..*,1,* Dye \"BLUE\nflip 1,1,1 top_shaft"
        );
    }

    #[test]
    fn a_selection_changes_as_javas_does() {
        let text = steps(
            "Selection one = util.select().position(1, 1, 1);
            scene.world().showSection(one.add(util.select().position(2, 1, 1)), Direction.UP);
            scene.world().showSection(one, Direction.UP);
            Selection two = one.add(util.select().position(3, 1, 1));
            scene.world().showSection(two, Direction.UP);
            two.substract(util.select().position(1, 1, 1));",
        );
        assert_eq!(
            text,
            "show 1,1,1+2,1,1 up\nshow 1,1,1 up\nshow 1,1,1+3,1,1~1,1,1 up"
        );
    }

    #[test]
    fn outlines_keep_their_slots() {
        let text = steps(
            "AABB bb = new AABB(new BlockPos(0, 1, 0)).inflate(1 / 16f, 0, 0);
            scene.overlay().chaseBoundingBoxOutline(PonderPalette.GREEN, new Object(), bb, 5);
            scene.overlay().chaseBoundingBoxOutline(PonderPalette.GREEN, new Object(),
                bb.move(0, 1, 0).contract(0, .75, 0), 5);
            scene.overlay().showFilterSlotInput(util.vector().of(1, 1, 0), Direction.NORTH, 6);",
        );
        assert_eq!(
            text,
            "box 5 #1 -0.0625,1,0,1.0625,2,1 green\nbox 5 #2 -0.0625,2,0,1.0625,2.25,1 green\n\
             value-box 6 1,1,0.023438 0.085938,0.085938,0"
        );
    }

    #[test]
    fn what_isnt_known_stops_a_scene() {
        for (body, why) in [
            ("scene.scaleSceneView(.5f);", "scene.scaleSceneView"),
            ("scene.world().createItemOnBelt(a);", "the name a"),
            (
                "scene.overlay().showText(5).independent(3);",
                "window.independent",
            ),
            (
                "scene.world().modifyKineticSpeed(util.select().layer(0), f -> f + 1);",
                "a speed that isn't a number of times the one before",
            ),
            ("while (true) scene.idle(1);", "a while_statement"),
            (
                "scene.world().setBlock(util.grid().at(0, 0, 0), AllBlocks.NOTHING.getDefaultState(), true);",
                "the block AllBlocks.NOTHING",
            ),
        ] {
            assert_eq!(run(body).err().as_deref(), Some(why), "{body}");
        }
    }

    #[test]
    fn a_shipped_scene_that_stops_is_an_error() {
        let e = shipped(&[], &BTreeMap::new()).unwrap_err();
        assert!(e.contains(SHIPPED[0]), "{e}");
    }

    #[test]
    fn every_shipped_scene_has_an_item_and_can_be_read() {
        let text = include_str!("../../../create/src/glue/ponder/scenes.txt");
        let book: Book = text.parse().unwrap();
        assert_eq!(book.scenes.len(), SHIPPED.len());
        for scene in &book.scenes {
            assert!(book.items.iter().any(|(_, all)| all.contains(&scene.id)));
        }
        for (_, all) in &book.items {
            assert!(all.iter().all(|id| book.scene(id).is_some()));
        }
        assert_eq!(book.to_string(), text);
    }
}
