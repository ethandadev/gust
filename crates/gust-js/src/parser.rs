use std::collections::HashSet;
use std::rc::Rc;

use super::lexer::{tokenize, Tag, Token};
use super::{Error, Value, MAX_EXPRESSION_HEIGHT, MAX_NESTING};

/// The text and URL of one parsed script, shared by every function defined in it so that
/// stack traces can turn byte offsets into `line:column`.
pub(super) struct Source {
    pub url: Rc<str>,
    pub text: Rc<str>,
    line_starts: std::cell::OnceCell<Vec<u32>>,
    ascii: std::cell::OnceCell<bool>,
}

impl Source {
    pub(super) fn new(url: &str, text: &str) -> Rc<Self> {
        Rc::new(Self {
            url: Rc::from(url),
            text: Rc::from(text),
            line_starts: std::cell::OnceCell::new(),
            ascii: std::cell::OnceCell::new(),
        })
    }

    /// One-based line and UTF-16 column of a byte offset.
    pub(super) fn line_column(&self, offset: usize) -> (usize, usize) {
        let text: &str = &self.text;
        let starts = self.line_starts.get_or_init(|| {
            let mut starts = vec![0u32];
            for (index, byte) in text.bytes().enumerate() {
                if byte == b'\n' {
                    starts.push(index as u32 + 1);
                }
            }
            starts
        });
        let mut end = offset.min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let line = starts.partition_point(|start| *start as usize <= end) - 1;
        let start = starts[line] as usize;
        let column = if *self.ascii.get_or_init(|| text.is_ascii()) {
            end - start
        } else {
            text[start..end].encode_utf16().count()
        };
        (line + 1, column + 1)
    }
}

pub(super) enum Stmt {
    Empty,
    Expr(Expr),
    Declare(Declaration, Bindings),
    Destructure(Declaration, Vec<Declarator>),
    Function(Rc<Function>),
    Class(Rc<Class>),
    Block(Vec<Stmt>),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    While(Expr, Box<Stmt>),
    DoWhile(Box<Stmt>, Expr),
    For(ForLoop),
    ForOf(ForOfLoop),
    Switch(Expr, Vec<SwitchCase>),
    Return(Option<Expr>),
    Throw(Expr),
    Try(
        Vec<Stmt>,
        Option<(Option<String>, Vec<Stmt>)>,
        Option<Vec<Stmt>>,
    ),
    Break(Option<String>),
    Continue(Option<String>),
    Label(String, Box<Stmt>),
}

/// The constant strings of one tagged template, shared by every evaluation of it.
pub(super) struct TemplateSite {
    pub id: u64,
    pub cooked: Vec<Option<String>>,
    pub raw: Vec<String>,
}

static NEXT_TEMPLATE_SITE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) struct SwitchCase {
    pub test: Option<Expr>,
    pub body: Vec<Stmt>,
}

pub(super) struct ForLoop {
    pub initializer: Option<ForInitializer>,
    pub condition: Option<Expr>,
    pub update: Option<Expr>,
    pub body: Box<Stmt>,
}

pub(super) struct ForOfLoop {
    pub enumerate: bool,
    pub is_await: bool,
    pub target: ForOfTarget,
    pub iterable: Expr,
    pub body: Box<Stmt>,
}

pub(super) enum ForOfTarget {
    Declare(Declaration, String),
    Pattern(Declaration, Pattern),
    AssignPattern(Pattern),
    Expression(Expr),
}

pub(super) enum ForInitializer {
    Declare(Declaration, Bindings),
    /// A declaration with destructuring patterns, plus the names it binds.
    Destructure(Declaration, Vec<Declarator>, Bindings),
    Expression(Expr),
}

pub(super) type Bindings = Vec<(String, Option<Expr>)>;

pub(super) enum Pattern {
    Name(String),
    /// An assignment target (identifier or member expression) outside declarations.
    Target(Box<Expr>),
    Array(Vec<Option<PatternElement>>, Option<Box<Pattern>>),
    Object(Vec<PatternProperty>, Option<Box<Pattern>>),
}

pub(super) struct PatternElement {
    pub target: Pattern,
    pub default: Option<Expr>,
}

pub(super) struct PatternProperty {
    pub key: PropKey,
    pub target: Pattern,
    pub default: Option<Expr>,
}

pub(super) struct Declarator {
    pub target: Pattern,
    pub init: Option<Expr>,
}

impl Pattern {
    /// Collects the names a declaration pattern binds.
    pub(super) fn names<'a>(&'a self, out: &mut Vec<&'a str>) {
        match self {
            Pattern::Name(name) => out.push(name),
            Pattern::Target(_) => {}
            Pattern::Array(elements, rest) => {
                for element in elements.iter().flatten() {
                    element.target.names(out);
                }
                if let Some(rest) = rest {
                    rest.names(out);
                }
            }
            Pattern::Object(properties, rest) => {
                for property in properties {
                    property.target.names(out);
                }
                if let Some(rest) = rest {
                    rest.names(out);
                }
            }
        }
    }
}

pub(super) fn declarator_names(declarators: &[Declarator]) -> Vec<&str> {
    let mut names = Vec::new();
    for declarator in declarators {
        declarator.target.names(&mut names);
    }
    names
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Declaration {
    Let,
    Const,
    Var,
}

pub(super) struct Function {
    pub strict: bool,
    pub name: Option<String>,
    pub params: Bindings,
    pub rest: Option<String>,
    pub body: Vec<Stmt>,
    pub kind: FunctionKind,
    pub asynchronous: bool,
    pub generator: bool,
    /// The body (or a nested arrow) uses `super` or `new.target`.
    pub uses_super: bool,
    pub source: Rc<Source>,
    /// Byte range of the function's source text (for `Function.prototype.toString`).
    pub span: std::cell::Cell<Option<(u32, u32)>>,
}

impl Function {
    /// The source text of the function as written, if known.
    pub(super) fn source_text(&self) -> Option<&str> {
        let (start, end) = self.span.get()?;
        self.source.text.get(start as usize..end as usize)
    }

    pub(super) fn length(&self) -> usize {
        self.params
            .iter()
            .take_while(|(_, init)| init.is_none())
            .count()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FunctionKind {
    Ordinary,
    Arrow,
    Method,
    Constructor,
    DerivedConstructor,
}

pub(super) struct Expr {
    pub kind: ExprKind,
    /// Byte offset of the call or construction, for stack traces; zero elsewhere.
    pub pos: u32,
    height: usize,
    grouped: bool,
    strict_directive: bool,
}

impl Expr {
    pub(super) fn leaf_variable(name: String) -> Self {
        Self::leaf(ExprKind::Variable(name))
    }

    fn leaf(kind: ExprKind) -> Self {
        Self {
            kind,
            pos: 0,
            height: 1,
            grouped: false,
            strict_directive: false,
        }
    }

    fn enclosing(kind: ExprKind, child_height: usize) -> Result<Self, Error> {
        if child_height >= MAX_EXPRESSION_HEIGHT {
            return Err(Error::limit("expression depth"));
        }
        Ok(Self {
            kind,
            pos: 0,
            height: child_height + 1,
            grouped: false,
            strict_directive: false,
        })
    }

    fn is_target(&self) -> bool {
        matches!(self.kind, ExprKind::Variable(_) | ExprKind::Member(..))
    }
}

pub(super) enum ExprKind {
    Literal(Value),
    Regex(String, String),
    Template(Vec<(String, Expr)>, String),
    /// tag`...`: the tag expression, its template site, and the substitutions.
    TaggedTemplate(Box<Expr>, Rc<TemplateSite>, Vec<Expr>),
    Variable(String),
    This,
    /// `this` inside a derived constructor: bound by `super()`.
    DerivedThis,
    SuperCall(Vec<Expr>),
    SuperMember(Box<Expr>, bool),
    NewTarget,
    Class(Rc<Class>),
    ImportMeta,
    DynamicImport(Box<Expr>, Rc<str>),
    Array(Vec<ArrayItem>),
    Object(Vec<ObjectMember>),
    Function(Rc<Function>),
    Unary(Unary, Box<Expr>),
    Await(Box<Expr>),
    Yield(Option<Box<Expr>>, bool),
    Binary(Binary, Box<Expr>, Box<Expr>),
    Assign(Option<Binary>, Box<Expr>, Box<Expr>),
    AssignPattern(Box<Pattern>, Box<Expr>),
    Spread(Box<Expr>),
    Update(i8, bool, Box<Expr>),
    Conditional(Box<Expr>, Box<Expr>, Box<Expr>),
    Sequence(Vec<Expr>),
    Member(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    OptionalMember(Box<Expr>, Box<Expr>),
    OptionalCall(Box<Expr>, Vec<Expr>),
    Chain(Box<Expr>),
    New(Box<Expr>, Vec<Expr>),
}

pub(super) struct Class {
    pub name: Option<String>,
    pub superclass: Option<Expr>,
    pub constructor: Rc<Function>,
    pub members: Vec<ClassMember>,
}

pub(super) struct ClassMember {
    pub is_static: bool,
    pub key: PropKey,
    pub kind: MemberKind,
}

pub(super) enum MemberKind {
    Method(Rc<Function>),
    Getter(Rc<Function>),
    Setter(Rc<Function>),
    Field(Option<Rc<Function>>),
    StaticBlock(Rc<Function>),
}

pub(super) enum PropKey {
    Name(String),
    Computed(Box<Expr>),
}

pub(super) enum ObjectMember {
    Value(PropKey, Expr),
    Getter(PropKey, Rc<Function>),
    Setter(PropKey, Rc<Function>),
    Spread(Expr),
    Proto(Expr),
    /// `{ a = 1 }` is only valid when the literal is reinterpreted as a pattern.
    CoverInit(String, Expr),
}

pub(super) enum ArrayItem {
    Hole,
    Value(Expr),
    Spread(Expr),
}

#[derive(Clone, Copy)]
pub(super) enum Unary {
    Not,
    BitNot,
    Plus,
    Minus,
    Typeof,
    Void,
    Delete,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Binary {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    Exponent,
    StrictEqual,
    StrictNotEqual,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    In,
    Instanceof,
    And,
    Or,
    Nullish,
    BitAnd,
    BitOr,
    BitXor,
    LeftShift,
    RightShift,
    UnsignedRightShift,
}

pub(super) fn parse(source: &str, url: &str) -> Result<Vec<Stmt>, Error> {
    parse_with_source(source, url).map(|(body, _)| body)
}

/// Parses a classic script and also returns its shared [`Source`].
pub(super) fn parse_with_source(source: &str, url: &str) -> Result<(Vec<Stmt>, Rc<Source>), Error> {
    let mut parser = Parser::new(source, url)?;
    parser.strict = parser.directive_prologue_is_strict(0);
    let body = parser.statements(Tag::End)?;
    parser.check_scope(&[&body], true, None)?;
    Ok((body, parser.info.clone()))
}

/// Parses the code of a direct `eval`: a script that inherits the caller's strictness.
pub(super) fn parse_eval(source: &str, strict: bool) -> Result<Vec<Stmt>, Error> {
    let mut parser = Parser::new(source, "")?;
    parser.strict = strict || parser.directive_prologue_is_strict(0);
    let body = parser.statements(Tag::End)?;
    parser.check_scope(&[&body], true, None)?;
    Ok(body)
}

/// True when every bracket in `source` is closed by its own kind and none is left open, so
/// the text cannot close or open a construct that surrounds it. The `Function` constructor
/// uses this to parse parameters and body as separate pieces of text.
pub(super) fn brackets_balanced(source: &str) -> bool {
    let Ok(tokens) = tokenize(source) else {
        return false;
    };
    let mut open = Vec::new();
    for token in &tokens {
        match token.tag {
            Tag::LeftBrace | Tag::LeftParen | Tag::LeftBracket => open.push(token.tag),
            Tag::RightBrace => {
                if open.pop() != Some(Tag::LeftBrace) {
                    return false;
                }
            }
            Tag::RightParen => {
                if open.pop() != Some(Tag::LeftParen) {
                    return false;
                }
            }
            Tag::RightBracket => {
                if open.pop() != Some(Tag::LeftBracket) {
                    return false;
                }
            }
            _ => {}
        }
    }
    open.is_empty()
}

pub(super) struct Module {
    pub body: Vec<Stmt>,
    pub requests: Vec<ModuleRequest>,
    pub exports: Vec<(String, String)>,
    pub uses_import_meta: bool,
}

pub(super) struct ModuleRequest {
    pub specifier: String,
    pub bindings: Vec<(String, String)>,
    pub export_all: bool,
}

pub(super) fn parse_module(source: &str) -> Result<Module, Error> {
    parse_module_with_url(source, "")
}

pub(super) fn parse_module_with_url(source: &str, url: &str) -> Result<Module, Error> {
    if source.len() > super::MAX_SOURCE_BYTES {
        return Err(Error::limit("source size"));
    }
    Parser::new(source, url)?.module()
}

struct Parser<'a> {
    tokens: Vec<Token>,
    closing_parens: Vec<usize>,
    source: &'a str,
    source_url: Rc<str>,
    info: Rc<Source>,
    cursor: usize,
    depth: usize,
    function_depth: usize,
    await_count: Option<usize>,
    in_generator: bool,
    in_parameters: bool,
    loop_depth: usize,
    switch_depth: usize,
    labels: Vec<(String, bool)>,
    allow_in: bool,
    module_scope: bool,
    strict: bool,
    /// Where the function about to be completed by `function_body` starts.
    span_start: Option<usize>,
    uses_import_meta: bool,
    params_extra: ParamExtras,
    this_in_derived: bool,
    saw_super: bool,
    private_scopes: Vec<PrivateScope>,
}

/// Private names declared by one class body and the references made inside it.
#[derive(Default)]
struct PrivateScope {
    /// name -> (is_static, kind bits: 1 getter, 2 setter, 4 anything else)
    declared: Vec<(String, bool, u8)>,
    references: Vec<String>,
}

#[derive(Default)]
struct ParamExtras {
    rest: Option<String>,
    prologue: Vec<Stmt>,
    non_simple: bool,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str, url: &str) -> Result<Self, Error> {
        let tokens = tokenize(source)?;
        let mut closing_parens = vec![0; tokens.len()];
        let mut opening = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            match token.tag {
                Tag::LeftParen => opening.push(index),
                Tag::RightParen => {
                    if let Some(start) = opening.pop() {
                        closing_parens[start] = index;
                    }
                }
                _ => {}
            }
        }
        Ok(Self {
            tokens,
            closing_parens,
            source,
            source_url: Rc::from(url),
            info: Source::new(url, source),
            cursor: 0,
            depth: 0,
            function_depth: 0,
            await_count: None,
            in_generator: false,
            in_parameters: false,
            loop_depth: 0,
            switch_depth: 0,
            labels: Vec::new(),
            allow_in: true,
            module_scope: false,
            strict: false,
            span_start: None,
            uses_import_meta: false,
            params_extra: ParamExtras::default(),
            this_in_derived: false,
            saw_super: false,
            private_scopes: Vec::new(),
        })
    }

    /// Records a `#name` reference to be resolved when its enclosing class closes.
    fn private_reference(&mut self, name: &str) -> Result<(), Error> {
        match self.private_scopes.last_mut() {
            Some(scope) => {
                scope.references.push(name.to_owned());
                Ok(())
            }
            None => Err(self.syntax(format_args!("private name {name} is not defined"))),
        }
    }

    fn declare_private(&mut self, name: &str, is_static: bool, kind: u8) -> Result<(), Error> {
        if name == "\0#constructor" {
            return Err(self.syntax("a class may not declare #constructor"));
        }
        let scope = self.private_scopes.last_mut().expect("class scope");
        let clash = scope
            .declared
            .iter()
            .any(|(existing, existing_static, bits)| {
                existing == name
                    && !(*existing_static == is_static && matches!((*bits, kind), (1, 2) | (2, 1)))
            });
        if clash {
            return Err(self.syntax(format_args!("duplicate private name {}", &name[1..])));
        }
        scope.declared.push((name.to_owned(), is_static, kind));
        Ok(())
    }

    /// Closes a class's private scope; names it does not declare belong to an outer class.
    fn close_private_scope(&mut self) -> Result<(), Error> {
        let scope = self.private_scopes.pop().expect("class scope");
        for name in scope.references {
            if scope
                .declared
                .iter()
                .any(|(declared, _, _)| *declared == name)
            {
                continue;
            }
            match self.private_scopes.last_mut() {
                Some(outer) => outer.references.push(name),
                None => {
                    return Err(
                        self.syntax(format_args!("private name {} is not defined", &name[1..]))
                    );
                }
            }
        }
        Ok(())
    }

    fn ends_in_private_member(expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Chain(inner) => Self::ends_in_private_member(inner),
            ExprKind::Member(_, key) | ExprKind::OptionalMember(_, key) => matches!(
                &key.kind,
                ExprKind::Literal(Value::String(name)) if name.starts_with('\0')
            ),
            _ => false,
        }
    }

    fn module(&mut self) -> Result<Module, Error> {
        self.module_scope = true;
        self.strict = true;
        let mut module = Module {
            body: Vec::new(),
            requests: Vec::new(),
            exports: Vec::new(),
            uses_import_meta: false,
        };
        while self.peek() != Tag::End {
            if self.peek() == Tag::Reserved
                && !matches!(self.peek_offset(1), Tag::Dot | Tag::LeftParen)
                && self.eat_word("import")
            {
                module.requests.push(self.import_declaration()?);
            } else if self.peek() == Tag::Reserved && self.eat_word("export") {
                self.export_declaration(&mut module)?;
            } else {
                module.body.push(self.statement()?);
            }
        }
        let mut names = HashSet::new();
        for (name, _) in &module.exports {
            if !names.insert(name) {
                return Err(self.syntax(format_args!("duplicate export {name}")));
            }
        }
        module.uses_import_meta = self.uses_import_meta;
        Ok(module)
    }

    fn import_declaration(&mut self) -> Result<ModuleRequest, Error> {
        let mut bindings = Vec::new();
        if self.peek() != Tag::String {
            if self.peek() == Tag::Identifier {
                bindings.push(("default".into(), self.identifier()?));
                if !self.eat(Tag::Comma) {
                    self.expect_word("from")?;
                    return self.module_request(bindings);
                }
            }
            if self.eat(Tag::Star) {
                self.expect_word("as")?;
                bindings.push(("*".into(), self.identifier()?));
            } else {
                self.expect(Tag::LeftBrace)?;
                while self.peek() != Tag::RightBrace {
                    let is_identifier = self.peek() == Tag::Identifier;
                    let source = self.property_name()?;
                    let local = if self.eat_word("as") {
                        self.identifier()?
                    } else if is_identifier && !is_strict_binding_name(&source) {
                        source.clone()
                    } else {
                        return Err(self.syntax("expected an import binding name"));
                    };
                    bindings.push((source, local));
                    if !self.eat(Tag::Comma) {
                        break;
                    }
                }
                self.expect(Tag::RightBrace)?;
            }
            self.expect_word("from")?;
        }
        self.module_request(bindings)
    }

    fn export_declaration(&mut self, module: &mut Module) -> Result<(), Error> {
        if self.eat(Tag::Default) {
            let synthetic = "<default>".to_owned();
            let start = self.current().start;
            let asynchronous = self.async_function_start();
            if asynchronous {
                self.advance();
            }
            let (local, statement) = if self.eat(Tag::Function) {
                let generator = self.eat(Tag::Star);
                let name = if self.peek() == Tag::Identifier {
                    self.identifier()?
                } else {
                    synthetic
                };
                let function = self.function(start, Some(name.clone()), asynchronous, generator)?;
                (name, Stmt::Function(function))
            } else {
                let value = self.assignment()?;
                self.terminate()?;
                (
                    synthetic.clone(),
                    Stmt::Declare(Declaration::Const, vec![(synthetic, Some(value))]),
                )
            };
            module.exports.push(("default".into(), local));
            module.body.push(statement);
            return Ok(());
        }
        if self.eat(Tag::LeftBrace) {
            let mut names = Vec::new();
            while self.peek() != Tag::RightBrace {
                let local = self.property_name()?;
                let exported = if self.eat_word("as") {
                    self.property_name()?
                } else {
                    local.clone()
                };
                names.push((exported, local));
                if !self.eat(Tag::Comma) {
                    break;
                }
            }
            self.expect(Tag::RightBrace)?;
            if self.eat_word("from") {
                let mut bindings = Vec::new();
                for (exported, name) in names {
                    let local = format!("<re-export {}>", module.exports.len());
                    bindings.push((name, local.clone()));
                    module.exports.push((exported, local));
                }
                module.requests.push(self.module_request(bindings)?);
            } else {
                self.terminate()?;
                module.exports.extend(names);
            }
            return Ok(());
        }
        if self.eat(Tag::Star) {
            if !self.eat_word("as") {
                self.expect_word("from")?;
                let mut request = self.module_request(Vec::new())?;
                request.export_all = true;
                module.requests.push(request);
                return Ok(());
            }
            let exported = self.property_name()?;
            self.expect_word("from")?;
            let local = format!("<re-export {}>", module.exports.len());
            module
                .requests
                .push(self.module_request(vec![("*".into(), local.clone())])?);
            module.exports.push((exported, local));
            return Ok(());
        }

        let statement = match self.peek() {
            Tag::Let | Tag::Const | Tag::Var | Tag::Function => self.statement()?,
            _ if self.word_is_reserved("class") => self.statement()?,
            _ if self.async_function_start() => self.statement()?,
            _ => return Err(self.syntax("expected an export declaration")),
        };
        let names: Vec<String> = match &statement {
            Stmt::Declare(_, bindings) => bindings.iter().map(|(name, _)| name.clone()).collect(),
            Stmt::Destructure(_, declarators) => declarator_names(declarators)
                .into_iter()
                .map(str::to_owned)
                .collect(),
            Stmt::Function(function) => function.name.iter().cloned().collect(),
            Stmt::Class(class) => class.name.iter().cloned().collect(),
            _ => unreachable!(),
        };
        module
            .exports
            .extend(names.into_iter().map(|name| (name.clone(), name)));
        module.body.push(statement);
        Ok(())
    }

    fn module_request(&mut self, bindings: Vec<(String, String)>) -> Result<ModuleRequest, Error> {
        if self.peek() != Tag::String {
            return Err(self.syntax("expected a module specifier string"));
        }
        let specifier = self
            .advance()
            .cooked
            .clone()
            .expect("string token has a value");
        self.terminate()?;
        Ok(ModuleRequest {
            specifier,
            bindings,
            export_all: false,
        })
    }

    fn eat_word(&mut self, word: &str) -> bool {
        let token = self.current();
        if &self.source[token.start..token.end] == word {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect_word(&mut self, word: &str) -> Result<(), Error> {
        if self.eat_word(word) {
            Ok(())
        } else {
            Err(self.syntax(format_args!("expected '{word}'")))
        }
    }

    fn statements(&mut self, end: Tag) -> Result<Vec<Stmt>, Error> {
        let mut statements = Vec::new();
        while self.peek() != end && self.peek() != Tag::End {
            statements.push(self.statement()?);
        }
        self.expect(end)?;
        Ok(statements)
    }

    fn statement(&mut self) -> Result<Stmt, Error> {
        self.nested(Self::statement_inner)
    }

    fn async_function_start(&self) -> bool {
        self.word_at(0, "async")
            && self.peek_offset(1) == Tag::Function
            && !self.tokens[self.cursor + 1].line_break_before
    }

    fn word_at(&self, offset: usize, word: &str) -> bool {
        self.tokens.get(self.cursor + offset).is_some_and(|token| {
            token.tag == Tag::Identifier && &self.source[token.start..token.end] == word
        })
    }

    fn statement_inner(&mut self) -> Result<Stmt, Error> {
        if self.async_function_start() {
            let start = self.current().start;
            self.advance();
            self.advance();
            let generator = self.eat(Tag::Star);
            let name = self.identifier()?;
            return Ok(Stmt::Function(self.function(
                start,
                Some(name),
                true,
                generator,
            )?));
        }
        if self.peek() == Tag::Identifier && self.peek_offset(1) == Tag::Colon {
            let name = self.identifier()?;
            if self.labels.iter().any(|(label, _)| label == &name) {
                return Err(self.syntax("duplicate label"));
            }
            self.expect(Tag::Colon)?;
            let mut offset = 0;
            while self.peek_offset(offset) == Tag::Identifier
                && self.peek_offset(offset + 1) == Tag::Colon
            {
                offset += 2;
            }
            let iteration = matches!(self.peek_offset(offset), Tag::For | Tag::While | Tag::Do);
            self.labels.push((name.clone(), iteration));
            let body = self.single_statement();
            self.labels.pop();
            return Ok(Stmt::Label(name, Box::new(body?)));
        }
        Ok(match self.peek() {
            Tag::Semicolon => {
                self.advance();
                Stmt::Empty
            }
            Tag::LeftBrace => Stmt::Block(self.block()?),
            Tag::Let | Tag::Const | Tag::Var => self.declaration()?,
            Tag::Reserved if self.word_is_reserved("class") => {
                let start = self.current().start;
                self.advance();
                let name = self.identifier()?;
                Stmt::Class(self.class_tail(start, Some(name))?)
            }
            Tag::Function => {
                let start = self.current().start;
                self.advance();
                let generator = self.eat(Tag::Star);
                let name = self.identifier()?;
                Stmt::Function(self.function(start, Some(name), false, generator)?)
            }
            Tag::If => {
                self.advance();
                let condition = self.parenthesized()?;
                let yes = Box::new(self.single_statement()?);
                let no = if self.eat(Tag::Else) {
                    Some(Box::new(self.single_statement()?))
                } else {
                    None
                };
                Stmt::If(condition, yes, no)
            }
            Tag::While => {
                self.advance();
                let condition = self.parenthesized()?;
                Stmt::While(condition, self.loop_body()?)
            }
            Tag::Do => {
                self.advance();
                let body = self.loop_body()?;
                self.expect(Tag::While)?;
                let condition = self.parenthesized()?;
                self.eat(Tag::Semicolon);
                Stmt::DoWhile(body, condition)
            }
            Tag::For => self.for_loop()?,
            Tag::Switch => self.switch_statement()?,
            Tag::Throw => {
                self.advance();
                if self.end_of_statement() {
                    return Err(self.syntax("expected expression after throw on the same line"));
                }
                let value = self.sequence()?;
                self.terminate()?;
                Stmt::Throw(value)
            }
            Tag::Try => {
                self.advance();
                let body = self.block()?;
                let handler = if self.eat(Tag::Catch) {
                    let mut pattern = None;
                    let binding = if self.eat(Tag::LeftParen) {
                        let name = if matches!(self.peek(), Tag::LeftBracket | Tag::LeftBrace) {
                            pattern = Some(self.binding_target()?);
                            "%catch".to_owned()
                        } else {
                            self.identifier()?
                        };
                        self.expect(Tag::RightParen)?;
                        Some(name)
                    } else {
                        None
                    };
                    let mut body = self.block()?;
                    if let Some(name) = &binding {
                        let mut lexical = Vec::new();
                        lexical_names(&body, &mut lexical);
                        if lexical.contains(&name.as_str()) && pattern.is_none() {
                            return Err(self.syntax(format_args!(
                                "identifier {name} has already been declared"
                            )));
                        }
                    }
                    if let Some(target) = pattern {
                        body.insert(
                            0,
                            Stmt::Destructure(
                                Declaration::Let,
                                vec![Declarator {
                                    target,
                                    init: Some(Expr::leaf(ExprKind::Variable("%catch".into()))),
                                }],
                            ),
                        );
                    }
                    Some((binding, body))
                } else {
                    None
                };
                let finalizer = if self.eat(Tag::Finally) {
                    Some(self.block()?)
                } else {
                    None
                };
                if handler.is_none() && finalizer.is_none() {
                    return Err(self.syntax("try requires catch or finally"));
                }
                Stmt::Try(body, handler, finalizer)
            }
            Tag::Return => {
                if self.function_depth == 0 {
                    return Err(self.syntax("return outside a function"));
                }
                self.advance();
                let value = if self.end_of_statement() {
                    None
                } else {
                    Some(self.sequence()?)
                };
                self.terminate()?;
                Stmt::Return(value)
            }
            Tag::Break | Tag::Continue => {
                let tag = self.advance().tag;
                let label = if !self.current().line_break_before && self.peek() == Tag::Identifier {
                    Some(self.identifier()?)
                } else {
                    None
                };
                if let Some(name) = &label {
                    let Some((_, iteration)) =
                        self.labels.iter().rev().find(|(label, _)| label == name)
                    else {
                        return Err(self.syntax("unknown label"));
                    };
                    if tag == Tag::Continue && !iteration {
                        return Err(self.syntax("continue label is not a loop"));
                    }
                } else if self.loop_depth == 0 && (tag == Tag::Continue || self.switch_depth == 0) {
                    return Err(self.syntax("loop control outside a loop"));
                }
                self.terminate()?;
                if tag == Tag::Break {
                    Stmt::Break(label)
                } else {
                    Stmt::Continue(label)
                }
            }
            _ => {
                let value = self.sequence()?;
                self.terminate()?;
                Stmt::Expr(value)
            }
        })
    }

    fn switch_statement(&mut self) -> Result<Stmt, Error> {
        self.expect(Tag::Switch)?;
        let discriminant = self.parenthesized()?;
        self.expect(Tag::LeftBrace)?;
        self.switch_depth += 1;
        let result = self.switch_cases();
        self.switch_depth -= 1;
        Ok(Stmt::Switch(discriminant, result?))
    }

    fn switch_cases(&mut self) -> Result<Vec<SwitchCase>, Error> {
        let mut cases = Vec::new();
        let mut default_seen = false;
        while self.peek() != Tag::RightBrace {
            let test = if self.eat(Tag::Case) {
                Some(self.sequence()?)
            } else if self.eat(Tag::Default) {
                if default_seen {
                    return Err(self.syntax("duplicate switch default"));
                }
                default_seen = true;
                None
            } else {
                return Err(self.syntax("expected case or default"));
            };
            self.expect(Tag::Colon)?;
            let mut body = Vec::new();
            while !matches!(
                self.peek(),
                Tag::Case | Tag::Default | Tag::RightBrace | Tag::End
            ) {
                body.push(self.statement()?);
            }
            cases.push(SwitchCase { test, body });
        }
        self.expect(Tag::RightBrace)?;
        let lists: Vec<&[Stmt]> = cases.iter().map(|case| case.body.as_slice()).collect();
        self.check_scope(&lists, false, None)?;
        Ok(cases)
    }

    fn single_statement(&mut self) -> Result<Stmt, Error> {
        if matches!(self.peek(), Tag::Let | Tag::Const | Tag::Function)
            || self.word_is_reserved("class")
            || self.async_function_start()
        {
            return Err(self.syntax("declaration requires a block here"));
        }
        self.statement()
    }

    fn declaration(&mut self) -> Result<Stmt, Error> {
        let (mode, declarators) = self.declarators()?;
        self.terminate()?;
        Ok(Self::declaration_statement(mode, declarators))
    }

    fn declaration_statement(mode: Declaration, declarators: Vec<Declarator>) -> Stmt {
        if declarators
            .iter()
            .all(|declarator| matches!(declarator.target, Pattern::Name(_)))
        {
            let bindings = declarators
                .into_iter()
                .map(|declarator| {
                    let Pattern::Name(name) = declarator.target else {
                        unreachable!()
                    };
                    (name, declarator.init)
                })
                .collect();
            Stmt::Declare(mode, bindings)
        } else {
            Stmt::Destructure(mode, declarators)
        }
    }

    fn declarators(&mut self) -> Result<(Declaration, Vec<Declarator>), Error> {
        let mode = match self.advance().tag {
            Tag::Let => Declaration::Let,
            Tag::Const => Declaration::Const,
            _ => Declaration::Var,
        };
        let mut declarators = Vec::new();
        loop {
            let target = self.binding_target()?;
            let init = if self.eat(Tag::Assign) {
                Some(self.assignment()?)
            } else if mode == Declaration::Const || !matches!(target, Pattern::Name(_)) {
                if !self.in_for_head_of_in() {
                    return Err(self.syntax("declaration requires an initializer"));
                }
                None
            } else {
                None
            };
            declarators.push(Declarator { target, init });
            if !self.eat(Tag::Comma) {
                break;
            }
        }
        Ok((mode, declarators))
    }

    /// True when a missing initializer is acceptable because `of`/`in` follows.
    fn in_for_head_of_in(&self) -> bool {
        !self.allow_in && (self.token_is_of(0) || self.peek() == Tag::In)
    }

    fn for_loop(&mut self) -> Result<Stmt, Error> {
        self.expect(Tag::For)?;
        let is_await = self.await_count.is_some() && self.word_at(0, "await");
        if is_await {
            self.advance();
            if let Some(count) = self.await_count.as_mut() {
                *count += 1;
            }
        }
        self.expect(Tag::LeftParen)?;
        if matches!(self.peek(), Tag::Let | Tag::Const | Tag::Var)
            && matches!(self.peek_offset(1), Tag::LeftBracket | Tag::LeftBrace)
        {
            let start = self.cursor;
            let old_allow_in = std::mem::replace(&mut self.allow_in, false);
            let head = self.declarators();
            self.allow_in = old_allow_in;
            let (mode, mut declarators) = head?;
            if declarators.len() == 1
                && declarators[0].init.is_none()
                && (self.token_is_of(0) || self.peek() == Tag::In)
            {
                let target = declarators.remove(0).target;
                let enumerate = self.advance().tag == Tag::In;
                let iterable = if enumerate {
                    self.sequence()?
                } else {
                    self.assignment()?
                };
                self.expect(Tag::RightParen)?;
                let body = self.loop_body()?;
                return Ok(Stmt::ForOf(ForOfLoop {
                    enumerate,
                    is_await,
                    target: ForOfTarget::Pattern(mode, target),
                    iterable,
                    body,
                }));
            }
            // A classic loop with a destructuring initializer: reparse generically below.
            self.cursor = start;
        }
        if matches!(self.peek(), Tag::Let | Tag::Const | Tag::Var)
            && self.peek_offset(1) == Tag::Identifier
            && (self.token_is_of(2) || self.peek_offset(2) == Tag::In)
        {
            let mode = match self.advance().tag {
                Tag::Let => Declaration::Let,
                Tag::Const => Declaration::Const,
                _ => Declaration::Var,
            };
            let name = self.identifier()?;
            let enumerate = self.advance().tag == Tag::In;
            let iterable = if enumerate {
                self.sequence()?
            } else {
                self.assignment()?
            };
            self.expect(Tag::RightParen)?;
            let body = self.loop_body()?;
            if mode != Declaration::Var {
                let mut names = HashSet::new();
                collect_variables(std::slice::from_ref(body.as_ref()), &mut names);
                if names.contains(name.as_str()) {
                    return Err(
                        self.syntax(format_args!("identifier {name} has already been declared"))
                    );
                }
            }
            return Ok(Stmt::ForOf(ForOfLoop {
                enumerate,
                is_await,
                target: ForOfTarget::Declare(mode, name),
                iterable,
                body,
            }));
        }
        let previous_allow_in = std::mem::replace(&mut self.allow_in, false);
        let initializer = (|| {
            Ok(match self.peek() {
                Tag::Semicolon => None,
                Tag::Let | Tag::Const | Tag::Var => {
                    let (mode, declarators) = self.declarators()?;
                    if declarators
                        .iter()
                        .all(|declarator| matches!(declarator.target, Pattern::Name(_)))
                    {
                        let bindings = declarators
                            .into_iter()
                            .map(|declarator| {
                                let Pattern::Name(name) = declarator.target else {
                                    unreachable!()
                                };
                                (name, declarator.init)
                            })
                            .collect();
                        Some(ForInitializer::Declare(mode, bindings))
                    } else {
                        let names = declarator_names(&declarators)
                            .into_iter()
                            .map(|name| (name.to_owned(), None))
                            .collect();
                        Some(ForInitializer::Destructure(mode, declarators, names))
                    }
                }
                _ => Some(ForInitializer::Expression(self.sequence()?)),
            })
        })();
        self.allow_in = previous_allow_in;
        let initializer = initializer?;
        if self.token_is_of(0) || self.peek() == Tag::In {
            let Some(ForInitializer::Expression(target)) = initializer else {
                return Err(self.syntax("invalid for-of target"));
            };
            let for_target = if matches!(target.kind, ExprKind::Array(_) | ExprKind::Object(_)) {
                ForOfTarget::AssignPattern(self.expression_pattern(target)?)
            } else if target.is_target() {
                ForOfTarget::Expression(target)
            } else {
                return Err(self.syntax("invalid for-of target"));
            };
            let enumerate = self.advance().tag == Tag::In;
            let iterable = if enumerate {
                self.sequence()?
            } else {
                self.assignment()?
            };
            self.expect(Tag::RightParen)?;
            let body = self.loop_body()?;
            return Ok(Stmt::ForOf(ForOfLoop {
                enumerate,
                is_await,
                target: for_target,
                iterable,
                body,
            }));
        }
        self.expect(Tag::Semicolon)?;
        let condition = if self.peek() == Tag::Semicolon {
            None
        } else {
            Some(self.sequence()?)
        };
        self.expect(Tag::Semicolon)?;
        let update = if self.peek() == Tag::RightParen {
            None
        } else {
            Some(self.sequence()?)
        };
        self.expect(Tag::RightParen)?;
        let body = self.loop_body()?;
        if let Some(
            ForInitializer::Declare(Declaration::Let | Declaration::Const, bindings)
            | ForInitializer::Destructure(Declaration::Let | Declaration::Const, _, bindings),
        ) = &initializer
        {
            let mut names = HashSet::new();
            collect_variables(std::slice::from_ref(body.as_ref()), &mut names);
            for (name, _) in bindings {
                if !names.insert(name) {
                    return Err(
                        self.syntax(format_args!("identifier {name} has already been declared"))
                    );
                }
            }
        }
        Ok(Stmt::For(ForLoop {
            initializer,
            condition,
            update,
            body,
        }))
    }

    fn token_is_of(&self, offset: usize) -> bool {
        self.tokens.get(self.cursor + offset).is_some_and(|token| {
            token.tag == Tag::Identifier && &self.source[token.start..token.end] == "of"
        })
    }

    fn loop_body(&mut self) -> Result<Box<Stmt>, Error> {
        self.loop_depth += 1;
        let body = self.single_statement();
        self.loop_depth -= 1;
        body.map(Box::new)
    }

    fn block(&mut self) -> Result<Vec<Stmt>, Error> {
        let body = self.block_unchecked()?;
        self.check_scope(&[&body], false, None)?;
        Ok(body)
    }

    fn block_unchecked(&mut self) -> Result<Vec<Stmt>, Error> {
        self.expect(Tag::LeftBrace)?;
        self.statements(Tag::RightBrace)
    }

    /// Early errors for one declaration scope: duplicate lexical names and
    /// lexical names that collide with `var` names or parameters.
    fn check_scope(
        &self,
        lists: &[&[Stmt]],
        function_level: bool,
        parameters: Option<&HashSet<String>>,
    ) -> Result<(), Error> {
        check_lexical_scope(lists, function_level, self.strict, parameters).map_err(|name| {
            self.syntax(format_args!("identifier {name} has already been declared"))
        })
    }

    fn function(
        &mut self,
        start: usize,
        name: Option<String>,
        asynchronous: bool,
        generator: bool,
    ) -> Result<Rc<Function>, Error> {
        let params = self.function_parameters(asynchronous, generator)?;
        self.span_start = Some(start);
        self.function_body(
            name,
            params,
            FunctionKind::Ordinary,
            asynchronous,
            generator,
        )
    }

    fn function_parameters(
        &mut self,
        reserve_await: bool,
        generator: bool,
    ) -> Result<Bindings, Error> {
        self.expect(Tag::LeftParen)?;
        let old_await_count = std::mem::replace(&mut self.await_count, reserve_await.then_some(0));
        let old_allow_in = std::mem::replace(&mut self.allow_in, true);
        let old_generator = std::mem::replace(&mut self.in_generator, generator);
        let old_parameters = std::mem::replace(&mut self.in_parameters, true);
        let params = self.parameters();
        self.in_generator = old_generator;
        self.in_parameters = old_parameters;
        self.allow_in = old_allow_in;
        let await_count = std::mem::replace(&mut self.await_count, old_await_count);
        let params = params?;
        if await_count.is_some_and(|count| count > 0) {
            return Err(self.syntax("await is not allowed in parameter initializers"));
        }
        self.expect(Tag::RightParen)?;
        Ok(params)
    }

    fn function_body(
        &mut self,
        name: Option<String>,
        params: Bindings,
        kind: FunctionKind,
        asynchronous: bool,
        generator: bool,
    ) -> Result<Rc<Function>, Error> {
        let start = self.span_start.take();
        if asynchronous
            && (name.as_deref() == Some("await") || params.iter().any(|(name, _)| name == "await"))
        {
            return Err(self.syntax("await cannot be an async function binding"));
        }
        let extras = std::mem::take(&mut self.params_extra);
        let has_defaults = extras.non_simple || params.iter().any(|(_, init)| init.is_some());
        let mut every_parameter: HashSet<String> =
            params.iter().map(|(name, _)| name.clone()).collect();
        every_parameter.extend(extras.rest.iter().cloned());
        for statement in &extras.prologue {
            if let Stmt::Destructure(_, declarators) = statement {
                every_parameter
                    .extend(declarator_names(declarators).into_iter().map(str::to_owned));
            }
        }
        let mut parameter_names: HashSet<String> = HashSet::new();
        let body_strict = self.strict || self.body_has_use_strict();
        if (body_strict || kind != FunctionKind::Ordinary || has_defaults)
            && params
                .iter()
                .any(|(name, _)| !parameter_names.insert(name.clone()))
        {
            return Err(self.syntax("duplicate function parameter"));
        }
        for statement in &extras.prologue {
            if let Stmt::Destructure(_, declarators) = statement {
                for name in declarator_names(declarators) {
                    if !parameter_names.insert(name.to_owned()) {
                        return Err(self.syntax("duplicate function parameter"));
                    }
                }
            }
        }
        if let Some(rest) = &extras.rest {
            if !parameter_names.insert(rest.clone()) {
                return Err(self.syntax("duplicate function parameter"));
            }
        }
        self.function_depth += 1;
        let derived_this = match kind {
            FunctionKind::Arrow => self.this_in_derived,
            FunctionKind::DerivedConstructor => true,
            _ => false,
        };
        let old_this_in_derived = std::mem::replace(&mut self.this_in_derived, derived_this);
        let old_saw_super = std::mem::replace(&mut self.saw_super, false);
        let old_await_count = std::mem::replace(&mut self.await_count, asynchronous.then_some(0));
        let old_strict = std::mem::replace(&mut self.strict, body_strict);
        let old_generator = std::mem::replace(&mut self.in_generator, generator);
        let old_in_parameters = std::mem::replace(&mut self.in_parameters, false);
        let old_loop_depth = std::mem::replace(&mut self.loop_depth, 0);
        let old_switch_depth = std::mem::replace(&mut self.switch_depth, 0);
        let old_labels = std::mem::take(&mut self.labels);
        let body = if kind == FunctionKind::Arrow && self.peek() != Tag::LeftBrace {
            self.assignment()
                .map(|value| vec![Stmt::Return(Some(value))])
        } else {
            self.block_unchecked()
        };
        let body = match body {
            Ok(body) => self
                .check_scope(&[&body], true, Some(&every_parameter))
                .map(|()| body),
            Err(error) => Err(error),
        };
        let await_count = std::mem::replace(&mut self.await_count, old_await_count);
        self.strict = old_strict;
        self.in_generator = old_generator;
        self.in_parameters = old_in_parameters;
        self.this_in_derived = old_this_in_derived;
        let used_super = self.saw_super;
        self.saw_super = old_saw_super || (kind == FunctionKind::Arrow && used_super);
        self.loop_depth = old_loop_depth;
        self.switch_depth = old_switch_depth;
        self.labels = old_labels;
        self.function_depth -= 1;
        let mut body = body?;
        if !extras.prologue.is_empty() {
            let mut full = extras.prologue;
            full.append(&mut body);
            body = full;
        }
        if has_defaults {
            if has_use_strict_directive(&body) {
                return Err(self.syntax("use strict directive with non-simple parameters"));
            }
            for statement in &body {
                let redeclared = match statement {
                    Stmt::Declare(mode, bindings) if *mode != Declaration::Var => bindings
                        .iter()
                        .any(|(name, _)| parameter_names.contains(name.as_str())),
                    Stmt::Destructure(mode, declarators) if *mode != Declaration::Var => {
                        declarator_names(declarators)
                            .iter()
                            .any(|name| parameter_names.contains(*name))
                    }
                    _ => false,
                };
                if redeclared {
                    return Err(self.syntax("lexical declaration redeclares a parameter"));
                }
            }
        }
        let _ = await_count;
        if body_strict {
            for (name, _) in &params {
                if is_strict_binding_name(name) {
                    return Err(self.syntax(format_args!("invalid strict mode binding {name}")));
                }
            }
            if let Some(name) = &name {
                if kind == FunctionKind::Ordinary && is_strict_binding_name(name) {
                    return Err(self.syntax(format_args!("invalid strict mode binding {name}")));
                }
            }
        }
        let end = self.tokens[self.cursor.saturating_sub(1)].end;
        Ok(Rc::new(Function {
            strict: body_strict,
            name,
            params,
            rest: extras.rest,
            body,
            kind,
            asynchronous,
            generator,
            uses_super: used_super,
            source: self.info.clone(),
            span: std::cell::Cell::new(start.map(|start| (start as u32, end as u32))),
        }))
    }

    /// Reports whether the string literals starting at `index` include `"use strict"`.
    fn directive_prologue_is_strict(&self, mut index: usize) -> bool {
        while self
            .tokens
            .get(index)
            .is_some_and(|token| token.tag == Tag::String)
        {
            let token = &self.tokens[index];
            let next = self.tokens.get(index + 1);
            let terminated = next.is_none_or(|next| {
                matches!(next.tag, Tag::Semicolon | Tag::RightBrace | Tag::End)
                    || next.line_break_before
            });
            if !terminated {
                return false;
            }
            if &self.source[token.start + 1..token.end - 1] == "use strict" {
                return true;
            }
            index += if next.is_some_and(|next| next.tag == Tag::Semicolon) {
                2
            } else {
                1
            };
        }
        false
    }

    /// Looks ahead at a function body's directive prologue.
    fn body_has_use_strict(&self) -> bool {
        self.peek() == Tag::LeftBrace && self.directive_prologue_is_strict(self.cursor + 1)
    }

    fn parameters(&mut self) -> Result<Bindings, Error> {
        let mut params: Bindings = Vec::new();
        let mut extras = ParamExtras::default();
        while self.peek() != Tag::RightParen {
            if params.len() >= 4096 {
                return Err(Error::limit("binding count"));
            }
            if self.eat(Tag::Spread) {
                extras.non_simple = true;
                let target = self.binding_target()?;
                match target {
                    Pattern::Name(name) => extras.rest = Some(name),
                    pattern => {
                        extras.rest = Some("%rest".into());
                        extras.prologue.push(Stmt::Destructure(
                            Declaration::Var,
                            vec![Declarator {
                                target: pattern,
                                init: Some(Expr::leaf(ExprKind::Variable("%rest".into()))),
                            }],
                        ));
                    }
                }
                break;
            }
            let element = self.binding_element()?;
            match element.target {
                Pattern::Name(name) => params.push((name, element.default)),
                pattern => {
                    extras.non_simple = true;
                    let name = format!("%p{}", params.len());
                    extras.prologue.push(Stmt::Destructure(
                        Declaration::Var,
                        vec![Declarator {
                            target: pattern,
                            init: Some(Expr::leaf(ExprKind::Variable(name.clone()))),
                        }],
                    ));
                    params.push((name, element.default));
                }
            }
            if !self.eat(Tag::Comma) {
                break;
            }
        }
        self.params_extra = extras;
        Ok(params)
    }

    fn parenthesized(&mut self) -> Result<Expr, Error> {
        self.expect(Tag::LeftParen)?;
        let previous_allow_in = std::mem::replace(&mut self.allow_in, true);
        let value = self.sequence();
        self.allow_in = previous_allow_in;
        let mut value = value?;
        self.expect(Tag::RightParen)?;
        value.grouped = true;
        Ok(value)
    }

    fn sequence(&mut self) -> Result<Expr, Error> {
        let first = self.assignment()?;
        if !self.eat(Tag::Comma) {
            return Ok(first);
        }
        let mut height = first.height;
        let mut expressions = vec![first];
        loop {
            let next = self.assignment()?;
            height = height.max(next.height);
            expressions.push(next);
            if !self.eat(Tag::Comma) {
                return Expr::enclosing(ExprKind::Sequence(expressions), height);
            }
        }
    }

    fn assignment(&mut self) -> Result<Expr, Error> {
        self.nested(Self::assignment_inner)
    }

    fn yield_expression(&mut self) -> Result<Expr, Error> {
        if self.in_parameters {
            return Err(self.syntax("yield is not allowed in parameters"));
        }
        self.advance();
        let next = self.current();
        let bare = next.line_break_before
            || matches!(
                next.tag,
                Tag::RightParen
                    | Tag::RightBracket
                    | Tag::RightBrace
                    | Tag::Comma
                    | Tag::Semicolon
                    | Tag::Colon
                    | Tag::End
                    | Tag::TemplateTail
            )
            || (!self.allow_in && self.peek() == Tag::In);
        let delegate = !bare && self.eat(Tag::Star);
        let argument = if bare {
            None
        } else {
            Some(Box::new(self.assignment()?))
        };
        let height = argument.as_ref().map_or(0, |value| value.height);
        Expr::enclosing(ExprKind::Yield(argument, delegate), height)
    }

    fn assignment_inner(&mut self) -> Result<Expr, Error> {
        if self.in_generator && self.word_at(0, "yield") {
            return self.yield_expression();
        }
        let arrow_start = self.current().start;
        let asynchronous = self.word_at(0, "async")
            && self
                .tokens
                .get(self.cursor + 1)
                .is_some_and(|token| !token.line_break_before)
            && self.arrow_parameter_start(1);
        if asynchronous {
            self.advance();
        }
        if let Some(params) = self.arrow_parameters(asynchronous)? {
            self.span_start = Some(arrow_start);
            let function =
                self.function_body(None, params, FunctionKind::Arrow, asynchronous, false)?;
            return Ok(Expr::leaf(ExprKind::Function(function)));
        }

        let mut left = self.binary(1)?;
        if self.eat(Tag::Question) {
            let yes = self.assignment()?;
            self.expect(Tag::Colon)?;
            let no = self.assignment()?;
            let height = left.height.max(yes.height).max(no.height);
            left = Expr::enclosing(
                ExprKind::Conditional(Box::new(left), Box::new(yes), Box::new(no)),
                height,
            )?;
        }
        if self.peek() == Tag::Assign
            && !left.grouped
            && matches!(left.kind, ExprKind::Array(_) | ExprKind::Object(_))
        {
            let pattern = self.expression_pattern(left)?;
            self.advance();
            let right = self.assignment()?;
            let height = right.height;
            return Expr::enclosing(
                ExprKind::AssignPattern(Box::new(pattern), Box::new(right)),
                height,
            );
        }
        let op = match self.peek() {
            Tag::Assign => None,
            Tag::PlusAssign => Some(Binary::Add),
            Tag::MinusAssign => Some(Binary::Subtract),
            Tag::StarAssign => Some(Binary::Multiply),
            Tag::StarStarAssign => Some(Binary::Exponent),
            Tag::SlashAssign => Some(Binary::Divide),
            Tag::PercentAssign => Some(Binary::Remainder),
            Tag::BitAndAssign => Some(Binary::BitAnd),
            Tag::BitOrAssign => Some(Binary::BitOr),
            Tag::BitXorAssign => Some(Binary::BitXor),
            Tag::LeftShiftAssign => Some(Binary::LeftShift),
            Tag::RightShiftAssign => Some(Binary::RightShift),
            Tag::UnsignedRightShiftAssign => Some(Binary::UnsignedRightShift),
            Tag::AndAssign => Some(Binary::And),
            Tag::OrAssign => Some(Binary::Or),
            Tag::NullishAssign => Some(Binary::Nullish),
            _ => return Ok(left),
        };
        self.validate_assignment_target(&left)?;
        self.advance();
        let right = self.assignment()?;
        let height = left.height.max(right.height);
        Expr::enclosing(
            ExprKind::Assign(op, Box::new(left), Box::new(right)),
            height,
        )
    }

    fn arrow_parameter_start(&self, offset: usize) -> bool {
        if self.peek_offset(offset) == Tag::Identifier {
            return self.peek_offset(offset + 1) == Tag::Arrow;
        }
        if self.peek_offset(offset) != Tag::LeftParen {
            return false;
        }
        let close = self.closing_parens[self.cursor + offset];
        close != 0
            && self
                .tokens
                .get(close + 1)
                .is_some_and(|token| token.tag == Tag::Arrow)
    }

    fn arrow_parameters(&mut self, asynchronous: bool) -> Result<Option<Bindings>, Error> {
        if !self.arrow_parameter_start(0) {
            return Ok(None);
        }
        if self.peek() == Tag::Identifier {
            let name = self.identifier()?;
            self.expect_arrow()?;
            return Ok(Some(vec![(name, None)]));
        }
        let params = self.function_parameters(
            asynchronous || self.await_count.is_some(),
            self.in_generator,
        )?;
        self.expect_arrow()?;
        Ok(Some(params))
    }

    fn expect_arrow(&mut self) -> Result<(), Error> {
        if self.current().line_break_before {
            return Err(self.syntax("unexpected line break before =>"));
        }
        self.expect(Tag::Arrow)
    }

    fn binary(&mut self, minimum: u8) -> Result<Expr, Error> {
        let mut left = self.unary()?;
        while let Some((precedence, op)) = binary_operator(self.peek()) {
            if matches!(op, Binary::In) && !self.allow_in {
                break;
            }
            if precedence < minimum {
                break;
            }
            self.advance();
            if matches!(op, Binary::Exponent)
                && matches!(left.kind, ExprKind::Unary(..) | ExprKind::Await(..))
                && !left.grouped
            {
                return Err(self.syntax("unary operator before ** needs parentheses"));
            }
            let right = self.binary(if matches!(op, Binary::Exponent) {
                precedence
            } else {
                precedence + 1
            })?;
            let conflicts = |expr: &Expr| {
                !expr.grouped
                    && matches!(
                        (&op, &expr.kind),
                        (
                            Binary::Nullish,
                            ExprKind::Binary(Binary::And | Binary::Or, ..)
                        ) | (
                            Binary::And | Binary::Or,
                            ExprKind::Binary(Binary::Nullish, ..)
                        )
                    )
            };
            if conflicts(&left) || conflicts(&right) {
                return Err(self.syntax("cannot mix ?? with && or || without parentheses"));
            }
            let height = left.height.max(right.height);
            left = Expr::enclosing(
                ExprKind::Binary(op, Box::new(left), Box::new(right)),
                height,
            )?;
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, Error> {
        if self.await_count.is_some() && self.word_at(0, "await") {
            self.advance();
            *self.await_count.as_mut().expect("async function") += 1;
            let value = self.nested(Self::unary)?;
            let height = value.height;
            return Expr::enclosing(ExprKind::Await(Box::new(value)), height);
        }
        if !self.at_new_target() && self.eat(Tag::New) {
            let new_pos = self.tokens[self.cursor - 1].start as u32;
            let token = self.current();
            if self.peek_offset(1) == Tag::LeftParen
                && &self.source[token.start..token.end] == "import"
            {
                return Err(self.syntax("dynamic import cannot be used with new"));
            }
            let value = self.nested(Self::postfix)?;
            if Self::contains_call(&value) {
                return Self::mark_new(value, new_pos);
            }
            let height = value.height;
            let mut created = Expr::enclosing(ExprKind::New(Box::new(value), Vec::new()), height)?;
            created.pos = new_pos;
            return Ok(created);
        }
        let op = match self.peek() {
            Tag::Bang => Unary::Not,
            Tag::BitNot => Unary::BitNot,
            Tag::Plus => Unary::Plus,
            Tag::Minus => Unary::Minus,
            Tag::Typeof => Unary::Typeof,
            Tag::Void => Unary::Void,
            Tag::Delete => Unary::Delete,
            Tag::Increment | Tag::Decrement => {
                let step = if self.advance().tag == Tag::Increment {
                    1
                } else {
                    -1
                };
                let operand = self.nested(Self::unary)?;
                return self.update(step, true, operand);
            }
            _ => return self.postfix(),
        };
        self.advance();
        let operand = self.nested(Self::unary)?;
        if self.strict
            && matches!(op, Unary::Delete)
            && matches!(operand.kind, ExprKind::Variable(_))
        {
            return Err(self.syntax("cannot delete an unqualified module identifier"));
        }
        if matches!(op, Unary::Delete) && Self::ends_in_private_member(&operand) {
            return Err(self.syntax("private fields cannot be deleted"));
        }
        let height = operand.height;
        Expr::enclosing(ExprKind::Unary(op, Box::new(operand)), height)
    }

    /// Parses call arguments after the opening parenthesis, through the closing one.
    fn call_arguments(&mut self) -> Result<Vec<Expr>, Error> {
        let mut args = Vec::new();
        while self.peek() != Tag::RightParen {
            if args.len() >= 4096 {
                return Err(Error::limit("call arguments"));
            }
            if self.eat(Tag::Spread) {
                let value = self.assignment()?;
                let height = value.height;
                args.push(Expr::enclosing(ExprKind::Spread(Box::new(value)), height)?);
            } else {
                args.push(self.assignment()?);
            }
            if !self.eat(Tag::Comma) {
                break;
            }
        }
        self.expect(Tag::RightParen)?;
        Ok(args)
    }

    /// A template token that opens a literal (starts with a backtick) rather than
    /// continuing a substitution (starts with a closing brace).
    fn at_template_start(&self) -> bool {
        let token = self.current();
        self.source.as_bytes().get(token.start) == Some(&b'`')
    }

    fn at_new_target(&self) -> bool {
        self.peek() == Tag::New
            && self.peek_offset(1) == Tag::Dot
            && self
                .tokens
                .get(self.cursor + 2)
                .is_some_and(|token| &self.source[token.start..token.end] == "target")
    }

    fn postfix(&mut self) -> Result<Expr, Error> {
        let mut value = self.primary()?;
        let mut optional = false;
        loop {
            value = match self.peek() {
                Tag::OptionalChain => {
                    self.advance();
                    optional = true;
                    if self.eat(Tag::LeftParen) {
                        let args = self.call_arguments()?;
                        let height = args
                            .iter()
                            .map(|arg| arg.height)
                            .fold(value.height, usize::max);
                        Expr::enclosing(ExprKind::OptionalCall(Box::new(value), args), height)?
                    } else {
                        let key = if self.eat(Tag::LeftBracket) {
                            let key = self.sequence()?;
                            self.expect(Tag::RightBracket)?;
                            key
                        } else if self.peek() == Tag::PrivateName {
                            let name = self.take_text();
                            self.private_reference(&format!("\0{name}"))?;
                            Expr::leaf(ExprKind::Literal(Value::String(format!("\0{name}"))))
                        } else {
                            Expr::leaf(ExprKind::Literal(Value::String(self.property_name()?)))
                        };
                        let height = value.height.max(key.height);
                        Expr::enclosing(
                            ExprKind::OptionalMember(Box::new(value), Box::new(key)),
                            height,
                        )?
                    }
                }
                Tag::TemplateHead | Tag::TemplateTail if self.at_template_start() => {
                    if optional {
                        return Err(self.syntax("tagged template in an optional chain"));
                    }
                    self.nested(|parser| parser.tagged_template(value))?
                }
                Tag::LeftParen => {
                    let pos = self.tokens[self.cursor.saturating_sub(1)].start as u32;
                    self.advance();
                    let args = self.call_arguments()?;
                    let height = args
                        .iter()
                        .map(|arg| arg.height)
                        .fold(value.height, usize::max);
                    let mut call = Expr::enclosing(ExprKind::Call(Box::new(value), args), height)?;
                    call.pos = pos;
                    call
                }
                Tag::Dot | Tag::LeftBracket => {
                    let key = if self.eat(Tag::Dot) {
                        if self.peek() == Tag::PrivateName {
                            let name = self.take_text();
                            self.private_reference(&format!("\0{name}"))?;
                            Expr::leaf(ExprKind::Literal(Value::String(format!("\0{name}"))))
                        } else {
                            Expr::leaf(ExprKind::Literal(Value::String(self.property_name()?)))
                        }
                    } else {
                        self.advance();
                        let key = self.sequence()?;
                        self.expect(Tag::RightBracket)?;
                        key
                    };
                    let height = value.height.max(key.height);
                    Expr::enclosing(ExprKind::Member(Box::new(value), Box::new(key)), height)?
                }
                Tag::Increment | Tag::Decrement if !self.current().line_break_before => {
                    let step = if self.advance().tag == Tag::Increment {
                        1
                    } else {
                        -1
                    };
                    return self.update(step, false, value);
                }
                _ => {
                    return if optional {
                        let height = value.height;
                        Expr::enclosing(ExprKind::Chain(Box::new(value)), height)
                    } else {
                        Ok(value)
                    }
                }
            };
        }
    }

    fn contains_call(value: &Expr) -> bool {
        // A parenthesized expression is one opaque operand: `new (f(x).y)(z)` constructs `f(x).y`.
        if value.grouped {
            return false;
        }
        match &value.kind {
            ExprKind::Call(..) => true,
            ExprKind::Member(base, _) => Self::contains_call(base),
            _ => false,
        }
    }

    fn mark_new(mut value: Expr, new_pos: u32) -> Result<Expr, Error> {
        match value.kind {
            ExprKind::Call(callee, args) => {
                // `new a.b(x).c(y)`: only the first argument list belongs to `new`.
                if Self::contains_call(&callee) {
                    let callee = Self::mark_new(*callee, new_pos)?;
                    value.kind = ExprKind::Call(Box::new(callee), args);
                } else {
                    value.kind = ExprKind::New(callee, args);
                    value.pos = new_pos;
                }
                Ok(value)
            }
            ExprKind::Member(base, key) => {
                let base = Self::mark_new(*base, new_pos)?;
                value.kind = ExprKind::Member(Box::new(base), key);
                Ok(value)
            }
            _ => {
                let height = value.height;
                Expr::enclosing(ExprKind::New(Box::new(value), Vec::new()), height)
            }
        }
    }

    fn update(&self, step: i8, prefix: bool, operand: Expr) -> Result<Expr, Error> {
        self.validate_assignment_target(&operand)?;
        let height = operand.height;
        Expr::enclosing(ExprKind::Update(step, prefix, Box::new(operand)), height)
    }

    fn validate_assignment_target(&self, target: &Expr) -> Result<(), Error> {
        if !target.is_target() {
            return Err(self.syntax("invalid assignment target"));
        }
        if self.strict
            && matches!(&target.kind, ExprKind::Variable(name) if name == "eval" || name == "arguments")
        {
            return Err(self.syntax("invalid module assignment target"));
        }
        Ok(())
    }

    fn primary(&mut self) -> Result<Expr, Error> {
        if self.async_function_start() {
            let start = self.current().start;
            self.advance();
            self.advance();
            let generator = self.eat(Tag::Star);
            let old_generator = std::mem::replace(&mut self.in_generator, generator);
            let name = if self.peek() == Tag::Identifier {
                self.identifier().map(Some)
            } else {
                Ok(None)
            };
            self.in_generator = old_generator;
            return Ok(Expr::leaf(ExprKind::Function(
                self.function(start, name?, true, generator)?,
            )));
        }
        let kind = match self.peek() {
            Tag::Identifier => {
                self.check_escaped_reserved(self.cursor)?;
                let name = self.take_text();
                if self.strict
                    && name != "arguments"
                    && name != "eval"
                    && is_strict_binding_name(&name)
                {
                    return Err(self.syntax(format_args!("invalid module identifier {name}")));
                }
                if self.in_generator && name == "yield" {
                    return Err(self.syntax("yield is reserved in a generator"));
                }
                ExprKind::Variable(name)
            }
            Tag::New if self.at_new_target() => {
                self.advance();
                self.advance();
                self.advance();
                self.saw_super = true;
                ExprKind::NewTarget
            }
            Tag::This => {
                self.advance();
                if self.this_in_derived {
                    ExprKind::DerivedThis
                } else {
                    ExprKind::This
                }
            }
            Tag::PrivateName if self.peek_offset(1) == Tag::In => {
                let name = self.take_text();
                self.private_reference(&format!("\0{name}"))?;
                ExprKind::Literal(Value::String(format!("\0{name}")))
            }
            Tag::Reserved if self.word_is_reserved("class") => {
                let start = self.current().start;
                self.advance();
                let name = if self.peek() == Tag::Identifier && !self.word_at(0, "extends") {
                    Some(self.identifier()?)
                } else {
                    None
                };
                return Ok(Expr::leaf(ExprKind::Class(self.class_tail(start, name)?)));
            }
            Tag::Reserved if self.word_is_reserved("super") => {
                self.advance();
                self.saw_super = true;
                if self.eat(Tag::LeftParen) {
                    let args = self.call_arguments()?;
                    let height = args.iter().map(|arg| arg.height).max().unwrap_or(0);
                    return Expr::enclosing(ExprKind::SuperCall(args), height);
                }
                let key = if self.eat(Tag::Dot) {
                    Expr::leaf(ExprKind::Literal(Value::String(self.property_name()?)))
                } else if self.eat(Tag::LeftBracket) {
                    let key = self.sequence()?;
                    self.expect(Tag::RightBracket)?;
                    key
                } else {
                    return Err(self.syntax("unexpected super"));
                };
                let height = key.height;
                return Expr::enclosing(
                    ExprKind::SuperMember(Box::new(key), self.this_in_derived),
                    height,
                );
            }
            Tag::Reserved if self.eat_word("import") => {
                if self.eat(Tag::LeftParen) {
                    let specifier = self.assignment()?;
                    self.eat(Tag::Comma);
                    self.expect(Tag::RightParen)?;
                    let height = specifier.height;
                    return Expr::enclosing(
                        ExprKind::DynamicImport(Box::new(specifier), Rc::clone(&self.source_url)),
                        height,
                    );
                }
                if !self.module_scope {
                    return Err(self.syntax("import.meta requires a module"));
                }
                self.expect(Tag::Dot)?;
                self.expect_word("meta")?;
                self.uses_import_meta = true;
                ExprKind::ImportMeta
            }
            Tag::Number => {
                let index = self.cursor;
                self.advance();
                let token = &self.tokens[index];
                let number = self.number(token)?;
                ExprKind::Literal(Value::Number(number))
            }
            Tag::BigInt => {
                let index = self.cursor;
                self.advance();
                let value = self.bigint(&self.tokens[index])?;
                ExprKind::Literal(Value::BigInt(Rc::new(value)))
            }
            Tag::String => {
                let index = self.cursor;
                self.advance();
                let value = self.tokens[index]
                    .cooked
                    .take()
                    .expect("string token value");
                let token = &self.tokens[index];
                let mut expr = Expr::leaf(ExprKind::Literal(Value::String(value)));
                expr.strict_directive =
                    &self.source[token.start + 1..token.end - 1] == "use strict";
                return Ok(expr);
            }
            Tag::Regex => {
                let token = self.advance();
                let raw = token.cooked.as_ref().expect("regex token value");
                let (pattern, flags) = raw.split_once('\0').expect("regex token separator");
                ExprKind::Regex(pattern.to_owned(), flags.to_owned())
            }
            Tag::TemplateHead | Tag::TemplateTail => return self.template_literal(),
            Tag::True | Tag::False => {
                ExprKind::Literal(Value::Bool(self.advance().tag == Tag::True))
            }
            Tag::Null => {
                self.advance();
                ExprKind::Literal(Value::Null)
            }
            Tag::Function => {
                let start = self.current().start;
                self.advance();
                let generator = self.eat(Tag::Star);
                let old_await_count = self.await_count.take();
                let old_generator = std::mem::replace(&mut self.in_generator, generator);
                let name = if self.peek() == Tag::Identifier {
                    self.identifier().map(Some)
                } else {
                    Ok(None)
                };
                self.await_count = old_await_count;
                self.in_generator = old_generator;
                ExprKind::Function(self.function(start, name?, false, generator)?)
            }
            Tag::LeftParen => return self.parenthesized(),
            Tag::LeftBracket => return self.array(),
            Tag::LeftBrace => return self.object(),
            _ => return Err(self.syntax("expected an expression")),
        };
        Ok(Expr::leaf(kind))
    }

    fn template_literal(&mut self) -> Result<Expr, Error> {
        let mut parts = Vec::new();
        let mut height = 0;
        loop {
            let token = self.advance();
            let bad_escape = token.bad_escape;
            let text = token.cooked.as_ref().expect("template token value").clone();
            if bad_escape {
                return Err(self.syntax("invalid escape sequence in template"));
            }
            if self.tokens[self.cursor - 1].tag == Tag::TemplateTail {
                return Expr::enclosing(ExprKind::Template(parts, text), height);
            }
            let expr = self.sequence()?;
            height = height.max(expr.height);
            parts.push((text, expr));
            if !matches!(self.peek(), Tag::TemplateHead | Tag::TemplateTail) {
                return Err(self.syntax("expected end of template substitution"));
            }
        }
    }

    fn tagged_template(&mut self, tag: Expr) -> Result<Expr, Error> {
        let mut cooked = Vec::new();
        let mut raw = Vec::new();
        let mut substitutions = Vec::new();
        let mut height = tag.height;
        loop {
            let index = self.cursor;
            self.advance();
            let token = &self.tokens[index];
            let tail = token.tag == Tag::TemplateTail;
            let delimiter = if tail { 1 } else { 2 };
            let segment = &self.source[token.start + 1..token.end - delimiter];
            raw.push(segment.replace("\r\n", "\n").replace('\r', "\n"));
            cooked.push(if token.bad_escape {
                None
            } else {
                token.cooked.clone()
            });
            if tail {
                break;
            }
            let expr = self.sequence()?;
            height = height.max(expr.height);
            substitutions.push(expr);
            if !matches!(self.peek(), Tag::TemplateHead | Tag::TemplateTail) {
                return Err(self.syntax("expected end of template substitution"));
            }
        }
        let site = Rc::new(TemplateSite {
            id: NEXT_TEMPLATE_SITE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            cooked,
            raw,
        });
        Expr::enclosing(
            ExprKind::TaggedTemplate(Box::new(tag), site, substitutions),
            height,
        )
    }

    fn array(&mut self) -> Result<Expr, Error> {
        self.expect(Tag::LeftBracket)?;
        let mut items = Vec::new();
        let mut height = 0;
        while self.peek() != Tag::RightBracket {
            if self.eat(Tag::Comma) {
                items.push(ArrayItem::Hole);
                continue;
            }
            let spread = self.eat(Tag::Spread);
            let item = self.assignment()?;
            height = height.max(item.height);
            items.push(if spread {
                ArrayItem::Spread(item)
            } else {
                ArrayItem::Value(item)
            });
            if !self.eat(Tag::Comma) {
                break;
            }
        }
        self.expect(Tag::RightBracket)?;
        Expr::enclosing(ExprKind::Array(items), height)
    }

    fn binding_target(&mut self) -> Result<Pattern, Error> {
        match self.peek() {
            Tag::LeftBracket => self.nested(Self::array_binding_pattern),
            Tag::LeftBrace => self.nested(Self::object_binding_pattern),
            _ => Ok(Pattern::Name(self.identifier()?)),
        }
    }

    fn binding_element(&mut self) -> Result<PatternElement, Error> {
        let target = self.binding_target()?;
        let default = if self.eat(Tag::Assign) {
            let old_allow_in = std::mem::replace(&mut self.allow_in, true);
            let value = self.assignment();
            self.allow_in = old_allow_in;
            Some(value?)
        } else {
            None
        };
        Ok(PatternElement { target, default })
    }

    fn array_binding_pattern(&mut self) -> Result<Pattern, Error> {
        self.expect(Tag::LeftBracket)?;
        let mut elements = Vec::new();
        let mut rest = None;
        loop {
            if elements.len() >= 4096 {
                return Err(Error::limit("binding count"));
            }
            match self.peek() {
                Tag::RightBracket => break,
                Tag::Comma => {
                    self.advance();
                    elements.push(None);
                    continue;
                }
                Tag::Spread => {
                    self.advance();
                    rest = Some(Box::new(self.binding_target()?));
                    break;
                }
                _ => elements.push(Some(self.binding_element()?)),
            }
            if self.peek() == Tag::RightBracket {
                break;
            }
            self.expect(Tag::Comma)?;
        }
        self.expect(Tag::RightBracket)?;
        Ok(Pattern::Array(elements, rest))
    }

    fn object_binding_pattern(&mut self) -> Result<Pattern, Error> {
        self.expect(Tag::LeftBrace)?;
        let mut properties = Vec::new();
        let mut rest = None;
        while self.peek() != Tag::RightBrace {
            if properties.len() >= 4096 {
                return Err(Error::limit("binding count"));
            }
            if self.eat(Tag::Spread) {
                rest = Some(Box::new(Pattern::Name(self.identifier()?)));
                break;
            }
            let short = self.peek() == Tag::Identifier;
            let key = self.property_key()?;
            if self.eat(Tag::Colon) {
                let element = self.binding_element()?;
                properties.push(PatternProperty {
                    key,
                    target: element.target,
                    default: element.default,
                });
            } else if short {
                let PropKey::Name(name) = &key else {
                    unreachable!()
                };
                let name = name.clone();
                if self.strict && is_strict_binding_name(&name) {
                    return Err(self.syntax(format_args!("invalid module binding name {name}")));
                }
                let default = if self.eat(Tag::Assign) {
                    let old_allow_in = std::mem::replace(&mut self.allow_in, true);
                    let value = self.assignment();
                    self.allow_in = old_allow_in;
                    Some(value?)
                } else {
                    None
                };
                properties.push(PatternProperty {
                    key,
                    target: Pattern::Name(name),
                    default,
                });
            } else {
                return Err(self.syntax("expected a binding property"));
            }
            if !self.eat(Tag::Comma) {
                break;
            }
        }
        self.expect(Tag::RightBrace)?;
        Ok(Pattern::Object(properties, rest))
    }

    /// Reinterprets an expression parsed as an array/object literal as an assignment pattern.
    fn expression_pattern(&self, expr: Expr) -> Result<Pattern, Error> {
        if expr.grouped && !matches!(expr.kind, ExprKind::Variable(_) | ExprKind::Member(..)) {
            return Err(self.syntax("invalid destructuring target"));
        }
        match expr.kind {
            ExprKind::Variable(_) | ExprKind::Member(..) => Ok(Pattern::Target(Box::new(expr))),
            ExprKind::Array(items) => {
                let mut elements = Vec::new();
                let mut rest = None;
                let count = items.len();
                for (position, item) in items.into_iter().enumerate() {
                    match item {
                        ArrayItem::Hole => elements.push(None),
                        ArrayItem::Value(value) => {
                            elements.push(Some(self.pattern_element(value)?));
                        }
                        ArrayItem::Spread(value) => {
                            if position + 1 != count {
                                return Err(self.syntax("rest element must be last"));
                            }
                            rest = Some(Box::new(self.expression_pattern(value)?));
                        }
                    }
                }
                Ok(Pattern::Array(elements, rest))
            }
            ExprKind::Object(members) => {
                let mut properties = Vec::new();
                let mut rest = None;
                let count = members.len();
                for (position, member) in members.into_iter().enumerate() {
                    match member {
                        ObjectMember::Value(key, value) => {
                            let element = self.pattern_element(value)?;
                            properties.push(PatternProperty {
                                key,
                                target: element.target,
                                default: element.default,
                            });
                        }
                        ObjectMember::Proto(value) => {
                            let element = self.pattern_element(value)?;
                            properties.push(PatternProperty {
                                key: PropKey::Name("__proto__".into()),
                                target: element.target,
                                default: element.default,
                            });
                        }
                        ObjectMember::CoverInit(name, default) => {
                            properties.push(PatternProperty {
                                key: PropKey::Name(name.clone()),
                                target: Pattern::Target(Box::new(Expr::leaf(ExprKind::Variable(
                                    name,
                                )))),
                                default: Some(default),
                            });
                        }
                        ObjectMember::Spread(value) => {
                            if position + 1 != count {
                                return Err(self.syntax("rest element must be last"));
                            }
                            rest = Some(Box::new(self.expression_pattern(value)?));
                        }
                        ObjectMember::Getter(..) | ObjectMember::Setter(..) => {
                            return Err(self.syntax("invalid destructuring target"));
                        }
                    }
                }
                Ok(Pattern::Object(properties, rest))
            }
            _ => Err(self.syntax("invalid destructuring target")),
        }
    }

    fn pattern_element(&self, expr: Expr) -> Result<PatternElement, Error> {
        if let ExprKind::Assign(None, target, default) = expr.kind {
            if !expr.grouped {
                return Ok(PatternElement {
                    target: self.expression_pattern(*target)?,
                    default: Some(*default),
                });
            }
            return Err(self.syntax("invalid destructuring target"));
        }
        Ok(PatternElement {
            target: self.expression_pattern(expr)?,
            default: None,
        })
    }

    fn word_is_reserved(&self, word: &str) -> bool {
        self.tokens.get(self.cursor).is_some_and(|token| {
            token.tag == Tag::Reserved && &self.source[token.start..token.end] == word
        })
    }

    fn class_member_key(&mut self) -> Result<PropKey, Error> {
        if self.peek() == Tag::PrivateName {
            let name = self.take_text();
            return Ok(PropKey::Name(format!("\0{name}")));
        }
        self.property_key()
    }

    /// Parses an optional initializer as a method-like function returning its value.
    fn field_initializer(&mut self) -> Result<Option<Rc<Function>>, Error> {
        if !self.eat(Tag::Assign) {
            return Ok(None);
        }
        self.function_depth += 1;
        let old_this = std::mem::replace(&mut self.this_in_derived, false);
        let old_super = std::mem::replace(&mut self.saw_super, false);
        let old_await = self.await_count.take();
        let old_in = std::mem::replace(&mut self.allow_in, true);
        let value = self.assignment();
        self.allow_in = old_in;
        self.await_count = old_await;
        self.this_in_derived = old_this;
        let uses_super = std::mem::replace(&mut self.saw_super, old_super);
        self.function_depth -= 1;
        Ok(Some(Rc::new(Function {
            strict: true,
            name: None,
            params: Vec::new(),
            rest: None,
            body: vec![Stmt::Return(Some(value?))],
            kind: FunctionKind::Method,
            asynchronous: false,
            generator: false,
            uses_super,
            source: self.info.clone(),
            span: Default::default(),
        })))
    }

    fn class_tail(&mut self, start: usize, name: Option<String>) -> Result<Rc<Class>, Error> {
        let old_strict = std::mem::replace(&mut self.strict, true);
        let result = self.class_tail_inner(start, name);
        self.strict = old_strict;
        result
    }

    fn class_tail_inner(&mut self, start: usize, name: Option<String>) -> Result<Rc<Class>, Error> {
        let superclass = if self.word_is_reserved("extends") {
            self.advance();
            Some(self.nested(Self::postfix)?)
        } else {
            None
        };
        let derived = superclass.is_some();
        self.expect(Tag::LeftBrace)?;
        self.private_scopes.push(PrivateScope::default());
        let result = self.class_body(start, name, superclass, derived);
        if result.is_ok() {
            self.close_private_scope()?;
        } else {
            self.private_scopes.pop();
        }
        result
    }

    fn class_body(
        &mut self,
        start: usize,
        name: Option<String>,
        superclass: Option<Expr>,
        derived: bool,
    ) -> Result<Rc<Class>, Error> {
        let mut constructor = None;
        let mut members = Vec::new();
        while self.peek() != Tag::RightBrace {
            if self.eat(Tag::Semicolon) {
                continue;
            }
            if members.len() >= 4096 {
                return Err(Error::limit("class member count"));
            }
            let mut is_static = false;
            if self.word_at(0, "static")
                && !matches!(
                    self.peek_offset(1),
                    Tag::LeftParen | Tag::Assign | Tag::Semicolon | Tag::RightBrace
                )
            {
                self.advance();
                is_static = true;
                if self.peek() == Tag::LeftBrace {
                    self.function_depth += 1;
                    let old_this = std::mem::replace(&mut self.this_in_derived, false);
                    let old_super = std::mem::replace(&mut self.saw_super, false);
                    let body = self.block();
                    self.this_in_derived = old_this;
                    let uses_super = std::mem::replace(&mut self.saw_super, old_super);
                    self.function_depth -= 1;
                    members.push(ClassMember {
                        is_static: true,
                        key: PropKey::Name(String::new()),
                        kind: MemberKind::StaticBlock(Rc::new(Function {
                            strict: true,
                            name: None,
                            params: Vec::new(),
                            rest: None,
                            body: body?,
                            kind: FunctionKind::Method,
                            asynchronous: false,
                            generator: false,
                            uses_super,
                            source: self.info.clone(),
                            span: Default::default(),
                        })),
                    });
                    continue;
                }
            }
            let member_start = self.current().start;
            let mut asynchronous = false;
            let mut accessor = None;
            if self.word_at(0, "async")
                && !self.tokens[self.cursor + 1].line_break_before
                && self.key_start(1)
            {
                self.advance();
                asynchronous = true;
            } else if (self.word_at(0, "get") || self.word_at(0, "set")) && self.key_start(1) {
                accessor = Some(self.word_at(0, "get"));
                self.advance();
            }
            let generator = accessor.is_none() && self.eat(Tag::Star);
            let key = self.class_member_key()?;
            if let PropKey::Name(private) = &key {
                if private.starts_with('\0') {
                    let kind = match accessor {
                        Some(true) => 1,
                        Some(false) => 2,
                        None => 4,
                    };
                    self.declare_private(private, is_static, kind)?;
                }
            }
            let is_constructor = !is_static
                && accessor.is_none()
                && !asynchronous
                && !generator
                && matches!(&key, PropKey::Name(name) if name == "constructor")
                && self.peek() == Tag::LeftParen;
            if self.peek() == Tag::LeftParen {
                if is_constructor {
                    if constructor.is_some() {
                        return Err(self.syntax("duplicate constructor"));
                    }
                    let kind = if derived {
                        FunctionKind::DerivedConstructor
                    } else {
                        FunctionKind::Constructor
                    };
                    let params = self.function_parameters(false, false)?;
                    constructor =
                        Some(self.function_body(name.clone(), params, kind, false, false)?);
                    continue;
                }
                let function = self.method_function(member_start, &key, asynchronous, generator)?;
                members.push(ClassMember {
                    is_static,
                    key,
                    kind: match accessor {
                        Some(true) => MemberKind::Getter(function),
                        Some(false) => MemberKind::Setter(function),
                        None => MemberKind::Method(function),
                    },
                });
            } else if accessor.is_some() || asynchronous || generator {
                return Err(self.syntax("expected a method"));
            } else {
                let init = self.field_initializer()?;
                self.terminate()?;
                members.push(ClassMember {
                    is_static,
                    key,
                    kind: MemberKind::Field(init),
                });
            }
        }
        self.expect(Tag::RightBrace)?;
        let class_end = self.tokens[self.cursor - 1].end;
        let constructor = match constructor {
            Some(constructor) => constructor,
            None => Rc::new(if derived {
                Function {
                    strict: true,
                    name: name.clone(),
                    params: Vec::new(),
                    rest: Some("args".into()),
                    body: vec![Stmt::Expr(Expr::leaf(ExprKind::SuperCall(vec![
                        Expr::leaf(ExprKind::Spread(Box::new(Expr::leaf(ExprKind::Variable(
                            "args".into(),
                        ))))),
                    ])))],
                    kind: FunctionKind::DerivedConstructor,
                    asynchronous: false,
                    generator: false,
                    uses_super: true,
                    source: self.info.clone(),
                    span: Default::default(),
                }
            } else {
                Function {
                    strict: true,
                    name: name.clone(),
                    params: Vec::new(),
                    rest: None,
                    body: Vec::new(),
                    kind: FunctionKind::Constructor,
                    asynchronous: false,
                    generator: false,
                    uses_super: false,
                    source: self.info.clone(),
                    span: Default::default(),
                }
            }),
        };
        // A class constructor's source text is the whole class.
        constructor.span.set(Some((start as u32, class_end as u32)));
        Ok(Rc::new(Class {
            name,
            superclass,
            constructor,
            members,
        }))
    }

    fn property_key(&mut self) -> Result<PropKey, Error> {
        match self.peek() {
            Tag::LeftBracket => {
                self.advance();
                let old_allow_in = std::mem::replace(&mut self.allow_in, true);
                let key = self.assignment();
                self.allow_in = old_allow_in;
                let key = key?;
                self.expect(Tag::RightBracket)?;
                Ok(PropKey::Computed(Box::new(key)))
            }
            Tag::String => {
                let index = self.cursor;
                self.advance();
                Ok(PropKey::Name(
                    self.tokens[index]
                        .cooked
                        .take()
                        .expect("string token value"),
                ))
            }
            Tag::Number => {
                let index = self.cursor;
                self.advance();
                Ok(PropKey::Name(super::number_string(
                    self.number(&self.tokens[index])?,
                )))
            }
            Tag::BigInt => {
                let index = self.cursor;
                self.advance();
                Ok(PropKey::Name(self.bigint(&self.tokens[index])?.to_string()))
            }
            _ => Ok(PropKey::Name(self.property_name()?)),
        }
    }

    /// True when the token at `offset` can begin a property key.
    fn key_start(&self, offset: usize) -> bool {
        !matches!(
            self.peek_offset(offset),
            Tag::Comma
                | Tag::Colon
                | Tag::LeftParen
                | Tag::RightBrace
                | Tag::Assign
                | Tag::Semicolon
                | Tag::End
        )
    }

    fn method_function(
        &mut self,
        start: usize,
        key: &PropKey,
        asynchronous: bool,
        generator: bool,
    ) -> Result<Rc<Function>, Error> {
        let name = match key {
            PropKey::Name(name) => Some(name.clone()),
            PropKey::Computed(_) => None,
        };
        let params = self.function_parameters(asynchronous, generator)?;
        self.span_start = Some(start);
        self.function_body(name, params, FunctionKind::Method, asynchronous, generator)
    }

    fn object(&mut self) -> Result<Expr, Error> {
        self.expect(Tag::LeftBrace)?;
        let mut members = Vec::new();
        let mut height = 0;
        while self.peek() != Tag::RightBrace {
            if members.len() >= 4096 {
                return Err(Error::limit("object literal size"));
            }
            if self.eat(Tag::Spread) {
                let value = self.assignment()?;
                height = height.max(value.height);
                members.push(ObjectMember::Spread(value));
            } else {
                let member_start = self.current().start;
                let mut asynchronous = false;
                let mut accessor = None;
                if self.word_at(0, "async")
                    && !self.tokens[self.cursor + 1].line_break_before
                    && self.key_start(1)
                {
                    self.advance();
                    asynchronous = true;
                } else if (self.word_at(0, "get") || self.word_at(0, "set")) && self.key_start(1) {
                    accessor = Some(self.word_at(0, "get"));
                    self.advance();
                }
                let generator = accessor.is_none() && self.eat(Tag::Star);
                let short = self.peek() == Tag::Identifier;
                let key = self.property_key()?;
                if let Some(is_getter) = accessor {
                    let function = self.method_function(member_start, &key, false, false)?;
                    members.push(if is_getter {
                        ObjectMember::Getter(key, function)
                    } else {
                        ObjectMember::Setter(key, function)
                    });
                } else if self.peek() == Tag::LeftParen {
                    let function =
                        self.method_function(member_start, &key, asynchronous, generator)?;
                    members.push(ObjectMember::Value(
                        key,
                        Expr::leaf(ExprKind::Function(function)),
                    ));
                } else if asynchronous || generator {
                    return Err(self.syntax("expected a method"));
                } else if self.eat(Tag::Colon) {
                    let value = self.assignment()?;
                    height = height.max(value.height);
                    if matches!(&key, PropKey::Name(name) if name == "__proto__") {
                        members.push(ObjectMember::Proto(value));
                    } else {
                        members.push(ObjectMember::Value(key, value));
                    }
                } else if short {
                    let PropKey::Name(name) = key else {
                        unreachable!()
                    };
                    if self.eat(Tag::Assign) {
                        let value = self.assignment()?;
                        height = height.max(value.height);
                        members.push(ObjectMember::CoverInit(name, value));
                    } else {
                        members.push(ObjectMember::Value(
                            PropKey::Name(name.clone()),
                            Expr::leaf(ExprKind::Variable(name)),
                        ));
                    }
                } else {
                    return Err(self.syntax("expected a property value"));
                }
            }
            if !self.eat(Tag::Comma) {
                break;
            }
        }
        self.expect(Tag::RightBrace)?;
        Expr::enclosing(ExprKind::Object(members), height)
    }

    fn number(&self, token: &Token) -> Result<f64, Error> {
        let text = &self.source[token.start..token.end];
        let cleaned;
        let text = if text.contains('_') {
            cleaned = text.replace('_', "");
            cleaned.as_str()
        } else {
            text
        };
        let bytes = text.as_bytes();
        if bytes.len() > 1 && bytes[0] == b'0' && bytes[1].is_ascii_digit() {
            if self.strict {
                return Err(Error::syntax(
                    token.start,
                    "legacy numeric literals are not allowed in strict mode",
                ));
            }
            if bytes.iter().all(|b| *b < b'8') {
                return Ok(text.chars().fold(0.0, |result, ch| {
                    result * 8.0 + f64::from(ch.to_digit(8).expect("octal digit"))
                }));
            }
        }
        let radix = match text.as_bytes().get(..2) {
            Some(b"0x" | b"0X") => Some(16),
            Some(b"0b" | b"0B") => Some(2),
            Some(b"0o" | b"0O") => Some(8),
            _ => None,
        };
        if let Some(radix) = radix {
            return Ok(text[2..].chars().fold(0.0, |result, ch| {
                result * f64::from(radix) + f64::from(ch.to_digit(radix).expect("lexed number"))
            }));
        }
        text.parse()
            .map_err(|_| Error::syntax(token.start, "invalid number"))
    }

    /// The value of a BigInt literal token (`1_000n`, `0xFFn`).
    fn bigint(&self, token: &Token) -> Result<super::BigInt, Error> {
        let text = self.source[token.start..token.end - 1].replace('_', "");
        let (digits, radix) = match text.as_bytes().get(..2) {
            Some(b"0x" | b"0X") => (&text[2..], 16),
            Some(b"0b" | b"0B") => (&text[2..], 2),
            Some(b"0o" | b"0O") => (&text[2..], 8),
            _ => (text.as_str(), 10),
        };
        super::BigInt::parse_digits(digits, radix)
            .ok_or_else(|| Error::syntax(token.start, "BigInt literal is too large"))
    }

    fn identifier(&mut self) -> Result<String, Error> {
        if self.peek() != Tag::Identifier {
            return Err(self.syntax("expected an identifier"));
        }
        self.check_escaped_reserved(self.cursor)?;
        let name = self.take_text();
        if (self.strict && is_strict_binding_name(&name))
            || (self.await_count.is_some() && name == "await")
            || (self.in_generator && name == "yield")
        {
            return Err(self.syntax(format_args!("invalid module binding name {name}")));
        }
        Ok(name)
    }

    fn property_name(&mut self) -> Result<String, Error> {
        let token = self.current();
        if !self.source[token.start..token.end]
            .chars()
            .next()
            .is_some_and(|ch| ch == '_' || ch == '$' || ch == '\\' || ch.is_alphabetic())
        {
            return Err(self.syntax("expected a property name"));
        }
        Ok(self.take_text())
    }

    fn take_text(&mut self) -> String {
        let index = self.cursor;
        self.advance();
        let token = &self.tokens[index];
        match (&token.tag, &token.cooked) {
            (Tag::Identifier, Some(name)) => name.clone(),
            _ => self.source[token.start..token.end].to_owned(),
        }
    }

    /// An escaped identifier may not spell a reserved word where a name is bound or read.
    fn check_escaped_reserved(&self, index: usize) -> Result<(), Error> {
        let token = &self.tokens[index];
        match (&token.tag, &token.cooked) {
            (Tag::Identifier, Some(name)) if super::lexer::is_reserved_word(name) => {
                Err(self.syntax(format_args!("keyword {name} must not contain escapes")))
            }
            _ => Ok(()),
        }
    }

    fn end_of_statement(&self) -> bool {
        self.current().line_break_before
            || matches!(self.peek(), Tag::Semicolon | Tag::RightBrace | Tag::End)
    }

    fn terminate(&mut self) -> Result<(), Error> {
        if self.eat(Tag::Semicolon) || self.end_of_statement() {
            Ok(())
        } else {
            Err(self.syntax("expected ';' or a line break"))
        }
    }

    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> Result<T, Error>) -> Result<T, Error> {
        if self.depth >= MAX_NESTING || !crate::stack::remaining() {
            return Err(Error::limit("parser nesting"));
        }
        self.depth += 1;
        let result = parse(self);
        self.depth -= 1;
        result
    }

    fn expect(&mut self, tag: Tag) -> Result<(), Error> {
        if self.eat(tag) {
            Ok(())
        } else {
            Err(self.syntax(format_args!("expected {tag:?}")))
        }
    }

    fn eat(&mut self, tag: Tag) -> bool {
        if self.peek() == tag {
            self.advance();
            true
        } else {
            false
        }
    }

    fn advance(&mut self) -> &Token {
        let index = self.cursor;
        if self.tokens[index].tag != Tag::End {
            self.cursor += 1;
        }
        &self.tokens[index]
    }

    fn current(&self) -> &Token {
        &self.tokens[self.cursor]
    }

    fn peek(&self) -> Tag {
        self.current().tag
    }

    fn peek_offset(&self, offset: usize) -> Tag {
        self.tokens
            .get(self.cursor + offset)
            .map_or(Tag::End, |token| token.tag)
    }

    fn syntax(&self, message: impl std::fmt::Display) -> Error {
        Error::syntax(self.current().start, message)
    }
}

fn is_strict_binding_name(name: &str) -> bool {
    matches!(
        name,
        "arguments"
            | "eval"
            | "await"
            | "yield"
            | "implements"
            | "interface"
            | "package"
            | "private"
            | "protected"
            | "public"
            | "static"
    )
}

pub(super) fn has_use_strict_directive(body: &[Stmt]) -> bool {
    body.iter()
        .map_while(|stmt| match stmt {
            Stmt::Expr(Expr {
                kind: ExprKind::Literal(Value::String(_)),
                grouped: false,
                strict_directive,
                ..
            }) => Some(*strict_directive),
            _ => None,
        })
        .any(|strict| strict)
}

/// Names bound by `let`, `const` and `class` declarations directly in `statements`.
fn lexical_names<'a>(statements: &'a [Stmt], names: &mut Vec<&'a str>) {
    for statement in statements {
        match statement {
            Stmt::Declare(mode, bindings) if *mode != Declaration::Var => {
                names.extend(bindings.iter().map(|(name, _)| name.as_str()));
            }
            Stmt::Destructure(mode, declarators) if *mode != Declaration::Var => {
                names.extend(declarator_names(declarators));
            }
            Stmt::Class(class) => names.extend(class.name.as_deref()),
            _ => {}
        }
    }
}

/// Checks one declaration scope (a block, a switch's case block, a function body
/// or a script); returns the first offending name.
fn check_lexical_scope(
    lists: &[&[Stmt]],
    function_level: bool,
    strict: bool,
    parameters: Option<&HashSet<String>>,
) -> Result<(), String> {
    let mut lexical: Vec<(&str, bool)> = Vec::new();
    let mut vars: HashSet<&str> = HashSet::new();
    for list in lists {
        collect_variables(list, &mut vars);
        let mut plain = Vec::new();
        lexical_names(list, &mut plain);
        for name in plain {
            if lexical.iter().any(|(existing, _)| *existing == name) {
                return Err(name.to_owned());
            }
            lexical.push((name, false));
        }
        for statement in list.iter() {
            let Stmt::Function(function) = statement else {
                continue;
            };
            let Some(name) = function.name.as_deref() else {
                continue;
            };
            if function_level {
                vars.insert(name);
                continue;
            }
            let ordinary = !function.generator && !function.asynchronous;
            match lexical.iter().find(|(existing, _)| *existing == name) {
                Some((_, true)) if !strict && ordinary => {}
                Some(_) => return Err(name.to_owned()),
                None => lexical.push((name, ordinary)),
            }
        }
    }
    for (name, _) in &lexical {
        if vars.contains(name) || parameters.is_some_and(|set| set.contains(*name)) {
            return Err((*name).to_owned());
        }
    }
    Ok(())
}

pub(super) fn collect_variables<'a>(statements: &'a [Stmt], names: &mut HashSet<&'a str>) {
    for statement in statements {
        match statement {
            Stmt::Declare(Declaration::Var, declarations) => {
                names.extend(declarations.iter().map(|(name, _)| name.as_str()));
            }
            Stmt::Destructure(Declaration::Var, declarators) => {
                names.extend(declarator_names(declarators))
            }
            Stmt::Block(body) => collect_variables(body, names),
            Stmt::Try(body, handler, finalizer) => {
                collect_variables(body, names);
                if let Some((_, body)) = handler {
                    collect_variables(body, names);
                }
                if let Some(body) = finalizer {
                    collect_variables(body, names);
                }
            }
            Stmt::If(_, yes, no) => {
                collect_variables(std::slice::from_ref(yes.as_ref()), names);
                if let Some(no) = no {
                    collect_variables(std::slice::from_ref(no.as_ref()), names);
                }
            }
            Stmt::While(_, body) | Stmt::DoWhile(body, _) => {
                collect_variables(std::slice::from_ref(body.as_ref()), names);
            }
            Stmt::For(ForLoop {
                initializer, body, ..
            }) => {
                match initializer {
                    Some(ForInitializer::Declare(Declaration::Var, declarations)) => {
                        names.extend(declarations.iter().map(|(name, _)| name.as_str()));
                    }
                    Some(ForInitializer::Destructure(Declaration::Var, declarators, _)) => {
                        names.extend(declarator_names(declarators));
                    }
                    _ => {}
                }
                collect_variables(std::slice::from_ref(body.as_ref()), names);
            }
            Stmt::ForOf(ForOfLoop { target, body, .. }) => {
                match target {
                    ForOfTarget::Declare(Declaration::Var, name) => {
                        names.insert(name);
                    }
                    ForOfTarget::Pattern(Declaration::Var, pattern) => {
                        let mut found = Vec::new();
                        pattern.names(&mut found);
                        names.extend(found);
                    }
                    _ => {}
                }
                collect_variables(std::slice::from_ref(body.as_ref()), names);
            }
            Stmt::Switch(_, cases) => {
                for case in cases {
                    collect_variables(&case.body, names);
                }
            }
            Stmt::Label(_, body) => collect_variables(std::slice::from_ref(body.as_ref()), names),
            _ => {}
        }
    }
}

fn binary_operator(tag: Tag) -> Option<(u8, Binary)> {
    Some(match tag {
        Tag::Or => (1, Binary::Or),
        Tag::Nullish => (1, Binary::Nullish),
        Tag::And => (2, Binary::And),
        Tag::BitOr => (3, Binary::BitOr),
        Tag::BitXor => (4, Binary::BitXor),
        Tag::BitAnd => (5, Binary::BitAnd),
        Tag::Equal => (6, Binary::Equal),
        Tag::NotEqual => (6, Binary::NotEqual),
        Tag::StrictEqual => (6, Binary::StrictEqual),
        Tag::StrictNotEqual => (6, Binary::StrictNotEqual),
        Tag::Less => (7, Binary::Less),
        Tag::LessEqual => (7, Binary::LessEqual),
        Tag::Greater => (7, Binary::Greater),
        Tag::GreaterEqual => (7, Binary::GreaterEqual),
        Tag::In => (7, Binary::In),
        Tag::Instanceof => (7, Binary::Instanceof),
        Tag::LeftShift => (8, Binary::LeftShift),
        Tag::RightShift => (8, Binary::RightShift),
        Tag::UnsignedRightShift => (8, Binary::UnsignedRightShift),
        Tag::Plus => (9, Binary::Add),
        Tag::Minus => (9, Binary::Subtract),
        Tag::Star => (10, Binary::Multiply),
        Tag::Slash => (10, Binary::Divide),
        Tag::Percent => (10, Binary::Remainder),
        Tag::StarStar => (11, Binary::Exponent),
        _ => return None,
    })
}
