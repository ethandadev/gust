//! Direct `eval(...)`: code that runs in the calling scope.
//!
//! A call whose callee is the plain identifier `eval` and which resolves to the intrinsic
//! `eval` function is a direct eval. The code sees the caller's variables, `this`,
//! `arguments`, `new.target` and `super`. Its `let`/`const`/`class` declarations are local to
//! the eval; in sloppy code its `var` and function declarations are created in the caller's
//! variable scope (so `eval('var x = 1')` leaves `x` behind), while strict code keeps them local.

use super::*;

impl Evaluator<'_> {
    /// Whether `function` is the intrinsic `eval`, so that a call through the name `eval` is
    /// a direct eval.
    pub(super) fn is_intrinsic_eval(&self, function: &Value) -> bool {
        let Value::Object(id) = function else {
            return false;
        };
        matches!(
            self.realm.objects.get(id.index).map(|object| &object.kind),
            Some(ObjectKind::Native(Native::Eval))
        )
    }

    pub(super) fn direct_eval(&mut self, args: &[Value], frame: &Frame) -> Result<Value, Error> {
        let input = args.first().cloned().unwrap_or(Value::Undefined);
        let is_trusted_script = self
            .realm
            .trusted_type_value(&input, TrustedType::Script)
            .is_some();
        if !is_trusted_script && !matches!(input, Value::String(_)) {
            return Ok(input);
        }
        // A TrustedScript is accepted as is; a string needs the default policy when the
        // document requires Trusted Types, and the embedder may forbid compiling strings.
        let source = match self.trusted_sink_value(input, TrustedType::Script, "eval")? {
            Value::String(source) => source,
            other => return Ok(other),
        };
        let source = &source;
        self.host
            .allow_string_compilation()
            .map_err(|message| Error::runtime("EvalError", message))?;
        if source.len() > MAX_SOURCE_BYTES {
            return Err(Error::limit("source size"));
        }
        let body = parser::parse_eval(source, self.strict).map_err(|error| match error.kind {
            Failure::Syntax => Error::runtime(
                "SyntaxError",
                error.message.trim_start_matches([':', ' ']).to_owned(),
            ),
            _ => error,
        })?;
        let strict = self.strict || has_use_strict_directive(&body);
        let previous = std::mem::replace(&mut self.strict, strict);
        let result = self.run_eval_body(&body, frame, strict);
        self.strict = previous;
        result
    }

    fn run_eval_body(
        &mut self,
        body: &[parser::Stmt],
        frame: &Frame,
        strict: bool,
    ) -> Result<Value, Error> {
        if strict || self.realm.environments[frame.env].module_code {
            // Strict eval code has a variable scope of its own.
            let env = self.realm.environment(frame.env, true)?;
            let eval_frame = Frame {
                env,
                receiver: frame.receiver.clone(),
            };
            self.prepare_scope(body, &eval_frame, true)?;
            return Ok(self.statements(body, &eval_frame)?.value());
        }

        // Sloppy eval: lexical declarations stay in a fresh scope, but `var`s and function
        // declarations belong to the calling function's (or the global) variable scope.
        let env = self.realm.environment(frame.env, false)?;
        let eval_frame = Frame {
            env,
            receiver: frame.receiver.clone(),
        };
        let target = self.realm.environments[frame.env].variables;
        let mut names = HashSet::new();
        collect_variables(body, &mut names);
        let mut functions = Vec::new();
        for statement in body {
            if let parser::Stmt::Function(function) = statement {
                if let Some(name) = function.name.as_deref() {
                    names.insert(name);
                    functions.push(name);
                }
            }
        }
        for name in &names {
            let clash = self.realm.environments[target]
                .bindings
                .get(*name)
                .is_some_and(|binding| binding.mode != Declaration::Var);
            if clash {
                return Err(Error::runtime(
                    "SyntaxError",
                    format!("Identifier '{name}' has already been declared"),
                ));
            }
        }
        self.prepare_scope(body, &eval_frame, false)?;
        for name in names {
            // Declaring an existing variable (or global property) leaves its value alone.
            if target == 0 || !self.realm.environments[target].bindings.contains_key(name) {
                self.define(target, name, Declaration::Var, Some(Value::Undefined))?;
            }
        }
        for name in functions {
            // `prepare_scope` made the function a lexical binding of the eval scope; move
            // the value to the variable scope where sloppy eval declares it.
            if let Some(binding) = self.realm.environments[env].bindings.remove(name) {
                if let Some(value) = binding.value {
                    self.initialize(target, name, value)?;
                }
            }
        }
        Ok(self.statements(body, &eval_frame)?.value())
    }
}
