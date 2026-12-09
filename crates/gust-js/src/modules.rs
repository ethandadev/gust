use super::*;

const MAX_MODULES_PER_GRAPH: usize = 256;
const MAX_MODULE_REQUESTS_PER_GRAPH: usize = 4096;
const MAX_MODULE_EXPORTS: usize = 4096;
const MAX_MODULE_SOURCE_BYTES: usize = 8 * 1024 * 1024;
const MAX_PENDING_DYNAMIC_IMPORTS: usize = 256;
const MAX_DYNAMIC_SPECIFIER_BYTES: usize = 16 * 1024;

/// A request for the host to load a module graph.
#[derive(Debug, PartialEq, Eq)]
pub struct DynamicImportRequest {
    pub id: u32,
    pub referrer: String,
    pub specifier: String,
}

#[derive(Default)]
pub(super) struct DynamicImports {
    next_id: u32,
    requests: Vec<DynamicImportRequest>,
    promises: HashMap<u32, ObjectId>,
}

#[derive(Clone, PartialEq, Eq)]
enum ExportResolution {
    Missing,
    Ambiguous,
    Binding(ModuleBinding),
}

impl ExportResolution {
    fn binding(self, key: &str, name: &str) -> Result<ModuleBinding, Error> {
        match self {
            Self::Binding(binding) => Ok(binding),
            Self::Missing => Err(Error::syntax_detail(format_args!(
                "module {key} does not export {name}"
            ))),
            Self::Ambiguous => Err(Error::syntax_detail(format_args!(
                "ambiguous export {name} in {key}"
            ))),
        }
    }
}

pub(super) type ModuleBinding = (EnvironmentId, String);
pub(super) struct ModuleRecord {
    exports: HashMap<String, ExportResolution>,
    namespace: Option<Value>,
    result: Result<(), Error>,
}

struct PendingModule {
    frame: Frame,
    body: Vec<Stmt>,
    dependencies: Vec<String>,
    star_exports: Vec<String>,
    imports: HashMap<String, (String, String)>,
    exports: HashMap<String, String>,
}

type ModuleResolver<'a> = dyn FnMut(&str, &str) -> Result<(String, String), String> + 'a;

impl Realm {
    /// Returns newly queued imports in evaluation order. Their promises remain pending.
    pub fn take_dynamic_import_requests(&mut self) -> Vec<DynamicImportRequest> {
        std::mem::take(&mut self.dynamic_imports.requests)
    }

    /// Completes a host load with the graph's canonical entry key and source, or a load error.
    /// Promise reactions run at the next microtask checkpoint.
    pub fn complete_dynamic_import(
        &mut self,
        id: u32,
        module: Result<(&str, &str), String>,
        host: &mut dyn Host,
        resolve: &mut ModuleResolver<'_>,
    ) -> Result<(), Error> {
        crate::stack::with_large_stack(|| {
            self.complete_dynamic_import_inner(id, module, host, resolve)
        })
    }

    fn complete_dynamic_import_inner(
        &mut self,
        id: u32,
        module: Result<(&str, &str), String>,
        host: &mut dyn Host,
        resolve: &mut ModuleResolver<'_>,
    ) -> Result<(), Error> {
        let Some(target) = self.dynamic_imports.promises.remove(&id) else {
            return Ok(());
        };
        self.dynamic_imports
            .requests
            .retain(|request| request.id != id);
        let result = module.map_err(Error::type_error).and_then(|(key, source)| {
            self.evaluate_module(key, source, host, resolve)?;
            self.module_namespace(key)
        });
        let mut evaluator = Evaluator::new(self, host);
        match result {
            Ok(namespace) => evaluator.resolve_promise(target, namespace),
            Err(error) => evaluator.reject_dynamic_import(target, error),
        }
    }

    fn module_namespace(&mut self, key: &str) -> Result<Value, Error> {
        let record = &self.modules[key];
        if let Some(namespace) = &record.namespace {
            return Ok(namespace.clone());
        }
        let namespace = ModuleGraph::namespace(self, namespace_bindings(&record.exports))?;
        self.modules
            .get_mut(key)
            .expect("evaluated module")
            .namespace = Some(namespace.clone());
        Ok(namespace)
    }

    /// Links and evaluates a module graph. The resolver supplies the canonical key
    /// and source for a specifier relative to its importing module.
    pub fn evaluate_module(
        &mut self,
        key: &str,
        source: &str,
        host: &mut dyn Host,
        resolve: &mut ModuleResolver<'_>,
    ) -> Result<(), Error> {
        self.evaluate_module_with_url(key, key, source, host, resolve)
    }

    /// Uses a separate metadata URL for an entry with an opaque graph key.
    pub fn evaluate_module_with_url(
        &mut self,
        key: &str,
        url: &str,
        source: &str,
        host: &mut dyn Host,
        resolve: &mut ModuleResolver<'_>,
    ) -> Result<(), Error> {
        crate::stack::with_large_stack(|| {
            self.evaluate_module_on_engine_stack(key, url, source, host, resolve)
        })
    }

    fn evaluate_module_on_engine_stack(
        &mut self,
        key: &str,
        url: &str,
        source: &str,
        host: &mut dyn Host,
        resolve: &mut ModuleResolver<'_>,
    ) -> Result<(), Error> {
        if let Some(record) = self.modules.get(key) {
            return record.result.clone();
        }

        let checkpoint = (
            self.environments.len(),
            self.objects.len(),
            self.stored_bytes,
        );
        let mut evaluator = Evaluator::new(self, host);
        let mut graph = ModuleGraph {
            pending: HashMap::new(),
            exports: HashMap::new(),
            namespaces: HashMap::new(),
            active: HashMap::new(),
            evaluation_stack: Vec::new(),
            next_index: 0,
            request_count: 0,
            source_bytes: 0,
        };
        let linked = graph
            .load(&mut evaluator, (key, url), source, resolve, 0)
            .and_then(|()| graph.link(&mut evaluator));
        if let Err(error) = linked {
            // Linking cannot expose newly allocated functions or namespaces to script.
            evaluator.realm.environments.truncate(checkpoint.0);
            evaluator.realm.objects.truncate(checkpoint.1);
            evaluator.realm.stored_bytes = checkpoint.2;
            return Err(error);
        }
        for (key, namespace) in &graph.namespaces {
            if let Some(record) = evaluator.realm.modules.get_mut(key) {
                record.namespace = Some(namespace.clone());
            }
        }
        let result = graph.evaluate(&mut evaluator, key, 0).map(|_| ());
        if let Err(error) = &result {
            while let Some(active) = graph.evaluation_stack.pop() {
                graph.cache_result(evaluator.realm, active, Err(error.clone()));
            }
        }
        result
    }
}

impl Evaluator<'_> {
    pub(super) fn dynamic_import(
        &mut self,
        specifier: Result<Value, Error>,
        referrer: &str,
    ) -> Result<Value, Error> {
        let target = self.new_promise()?;
        let result = specifier
            .and_then(|value| self.dynamic_import_specifier(value))
            .and_then(|specifier| {
                let imports = &mut self.realm.dynamic_imports;
                if imports.promises.len() >= MAX_PENDING_DYNAMIC_IMPORTS {
                    return Err(Error::range("too many pending dynamic imports"));
                }
                let id = imports
                    .next_id
                    .checked_add(1)
                    .ok_or_else(|| Error::range("too many dynamic imports"))?;
                imports.next_id = id;
                imports.promises.insert(id, target);
                imports.requests.push(DynamicImportRequest {
                    id,
                    referrer: referrer.to_owned(),
                    specifier,
                });
                Ok(())
            });
        if let Err(error) = result {
            if !error.catchable() {
                return Err(error);
            }
            self.reject_dynamic_import(target, error)?;
        }
        Ok(Value::Object(target))
    }

    fn dynamic_import_specifier(&mut self, value: Value) -> Result<String, Error> {
        let specifier = self.string_conversion(value)?;
        if specifier.len() > MAX_DYNAMIC_SPECIFIER_BYTES {
            return Err(Error::range("dynamic import specifier is too long"));
        }
        Ok(specifier)
    }

    fn reject_dynamic_import(&mut self, target: ObjectId, error: Error) -> Result<(), Error> {
        let error = match error.kind {
            Failure::Syntax => Error::runtime("SyntaxError", error.message),
            Failure::Limit => Error::range(error),
            Failure::Runtime("HostError") => Error::type_error(error.message),
            _ => error,
        };
        let reason = self.exception_value(error)?;
        self.settle_promise(target, true, reason)
    }
}

fn namespace_bindings(
    exports: &HashMap<String, ExportResolution>,
) -> HashMap<String, ModuleBinding> {
    exports
        .iter()
        .filter_map(|(name, resolution)| match resolution {
            ExportResolution::Binding(binding) => Some((name.clone(), binding.clone())),
            _ => None,
        })
        .collect()
}

struct ModuleGraph {
    pending: HashMap<String, PendingModule>,
    exports: HashMap<String, HashMap<String, ExportResolution>>,
    namespaces: HashMap<String, Value>,
    active: HashMap<String, usize>,
    evaluation_stack: Vec<String>,
    next_index: usize,
    request_count: usize,
    source_bytes: usize,
}

impl ModuleGraph {
    fn load(
        &mut self,
        evaluator: &mut Evaluator<'_>,
        (key, url): (&str, &str),
        source: &str,
        resolve: &mut ModuleResolver<'_>,
        depth: usize,
    ) -> Result<(), Error> {
        if self.pending.contains_key(key) || evaluator.realm.modules.contains_key(key) {
            return Ok(());
        }
        if depth >= MAX_CALL_DEPTH {
            return Err(Error::limit("module dependency depth"));
        }

        if self.pending.len() >= MAX_MODULES_PER_GRAPH {
            return Err(Error::limit("modules per graph"));
        }
        self.source_bytes = self.source_bytes.saturating_add(source.len());
        if self.source_bytes > MAX_MODULE_SOURCE_BYTES {
            return Err(Error::limit("module graph source size"));
        }
        let module = parser::parse_module_with_url(source, url)?;
        self.request_count += module.requests.len();
        if self.request_count > MAX_MODULE_REQUESTS_PER_GRAPH {
            return Err(Error::limit("module requests per graph"));
        }
        let env = evaluator.realm.environment(0, true)?;
        evaluator.realm.environments[env].module_scope = true;
        evaluator.realm.environments[env].module_code = true;
        if module.uses_import_meta {
            let metadata = evaluator
                .realm
                .host_record(&[("url", Value::String(url.into()))])?;
            let Value::Object(id) = metadata else {
                unreachable!()
            };
            evaluator.realm.objects[id.index].prototype = None;
            evaluator.realm.environments[env].import_meta = Some(id);
        }
        let frame = Frame {
            env,
            receiver: Value::Undefined,
        };
        for request in &module.requests {
            for (_, local) in &request.bindings {
                if evaluator.realm.environments[env]
                    .bindings
                    .contains_key(local)
                {
                    return Err(redeclaration(local));
                }
                evaluator.define(env, local, Declaration::Const, None)?;
            }
        }
        evaluator.prepare_scope(&module.body, &frame, true)?;
        self.pending.insert(
            key.into(),
            PendingModule {
                frame,
                body: module.body,
                dependencies: Vec::new(),
                star_exports: Vec::new(),
                imports: HashMap::new(),
                exports: module.exports.into_iter().collect(),
            },
        );

        for request in module.requests {
            let (dependency, source) = resolve(key, &request.specifier).map_err(Error::host)?;
            self.load(
                evaluator,
                (&dependency, &dependency),
                &source,
                resolve,
                depth + 1,
            )?;
            let pending = self.pending.get_mut(key).expect("module being loaded");
            for (name, local) in request.bindings {
                pending.imports.insert(local, (dependency.clone(), name));
            }
            if request.export_all {
                pending.star_exports.push(dependency.clone());
            }
            pending.dependencies.push(dependency);
        }
        Ok(())
    }

    fn export_names(
        &self,
        realm: &Realm,
        key: &str,
        visited: &mut HashSet<String>,
        names: &mut HashSet<String>,
        transitive: bool,
    ) -> Result<(), Error> {
        if !visited.insert(key.into()) {
            return Ok(());
        }
        if let Some(record) = realm.modules.get(key) {
            names.extend(
                record
                    .exports
                    .keys()
                    .filter(|name| !transitive || *name != "default")
                    .cloned(),
            );
        } else {
            let module = &self.pending[key];
            names.extend(
                module
                    .exports
                    .keys()
                    .filter(|name| !transitive || *name != "default")
                    .cloned(),
            );
            for dependency in &module.star_exports {
                self.export_names(realm, dependency, visited, names, true)?;
            }
        }
        if names.len() > MAX_MODULE_EXPORTS {
            return Err(Error::limit("module exports"));
        }
        Ok(())
    }

    fn resolve_export(
        &self,
        realm: &Realm,
        key: &str,
        name: &str,
        visited: &mut Vec<(String, String)>,
        budget: &mut usize,
    ) -> Result<ExportResolution, Error> {
        if visited.len() >= MAX_CALL_DEPTH || *budget == 0 {
            return Err(Error::limit("module export resolution"));
        }
        *budget -= 1;
        if visited
            .iter()
            .any(|(module, export)| module == key && export == name)
        {
            return Ok(ExportResolution::Missing);
        }
        visited.push((key.into(), name.into()));
        let result = self.resolve_export_inner(realm, key, name, visited, budget);
        visited.pop();
        result
    }

    fn resolve_export_inner(
        &self,
        realm: &Realm,
        key: &str,
        name: &str,
        visited: &mut Vec<(String, String)>,
        budget: &mut usize,
    ) -> Result<ExportResolution, Error> {
        if let Some(record) = realm.modules.get(key) {
            return Ok(record
                .exports
                .get(name)
                .cloned()
                .unwrap_or(ExportResolution::Missing));
        }
        let module = &self.pending[key];
        if let Some(local) = module.exports.get(name) {
            if let Some((key, name)) = module.imports.get(local) {
                if name != "*" {
                    return self.resolve_export(realm, key, name, visited, budget);
                }
            }
            let env = module.frame.env;
            if !realm.environments[env].bindings.contains_key(local) {
                return Err(Error::syntax_detail(format_args!(
                    "export {name} has no local binding {local}"
                )));
            }
            return Ok(ExportResolution::Binding((env, local.clone())));
        }
        let mut resolution = ExportResolution::Missing;
        if name == "default" {
            return Ok(resolution);
        }
        for dependency in &module.star_exports {
            let candidate = self.resolve_export(realm, dependency, name, visited, budget)?;
            match candidate {
                ExportResolution::Missing => {}
                ExportResolution::Ambiguous => return Ok(ExportResolution::Ambiguous),
                _ if resolution == ExportResolution::Missing => resolution = candidate,
                _ if resolution == candidate => {}
                _ => return Ok(ExportResolution::Ambiguous),
            }
        }
        Ok(resolution)
    }

    fn link(&mut self, evaluator: &mut Evaluator<'_>) -> Result<(), Error> {
        let mut budget = MAX_STEPS;
        for (key, module) in &self.pending {
            let mut names = HashSet::new();
            self.export_names(evaluator.realm, key, &mut HashSet::new(), &mut names, false)?;
            let mut exports = HashMap::new();
            for name in names {
                let result =
                    self.resolve_export(evaluator.realm, key, &name, &mut Vec::new(), &mut budget)?;
                if module.exports.contains_key(&name) {
                    result.clone().binding(key, &name)?;
                }
                exports.insert(name, result);
            }
            self.exports.insert(key.clone(), exports);
        }
        for key in self.exports.keys() {
            let module = &self.pending[key];
            for (local, (dependency, name)) in &module.imports {
                if name == "*" {
                    let cached = evaluator.realm.modules.get(dependency);
                    let namespace = self
                        .namespaces
                        .get(dependency)
                        .or_else(|| cached.and_then(|record| record.namespace.as_ref()));
                    let namespace = if let Some(namespace) = namespace {
                        namespace.clone()
                    } else {
                        let exports = self
                            .exports
                            .get(dependency)
                            .or_else(|| cached.map(|record| &record.exports))
                            .expect("module has linked exports");
                        let bindings = namespace_bindings(exports);
                        let namespace = Self::namespace(evaluator.realm, bindings)?;
                        self.namespaces
                            .insert(dependency.clone(), namespace.clone());
                        namespace
                    };
                    evaluator.initialize(module.frame.env, local, namespace)?;
                } else {
                    let target = self
                        .exports
                        .get(dependency)
                        .or_else(|| {
                            evaluator
                                .realm
                                .modules
                                .get(dependency)
                                .map(|record| &record.exports)
                        })
                        .and_then(|exports| exports.get(name))
                        .cloned()
                        .unwrap_or(ExportResolution::Missing)
                        .binding(dependency, name)?;
                    evaluator.realm.environments[module.frame.env]
                        .imports
                        .insert(local.clone(), target);
                }
            }
        }
        Ok(())
    }

    fn namespace(
        realm: &mut Realm,
        bindings: HashMap<String, ModuleBinding>,
    ) -> Result<Value, Error> {
        let value = realm.new_object(ObjectKind::Ordinary)?;
        let Value::Object(id) = value else {
            unreachable!()
        };
        let index = realm.check_object(id)?;
        let object = &mut realm.objects[index];
        object.prototype = None;
        let mut keys: Vec<_> = bindings.keys().cloned().collect();
        keys.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
        for key in &keys {
            object.properties.insert(key.clone(), Value::Undefined);
            object.non_configurable.insert(key.clone());
        }
        object.property_order = keys;
        object.module_exports = Some(bindings);
        Ok(value)
    }

    fn evaluate(
        &mut self,
        evaluator: &mut Evaluator<'_>,
        key: &str,
        depth: usize,
    ) -> Result<Option<usize>, Error> {
        if let Some(record) = evaluator.realm.modules.get(key) {
            return record.result.clone().map(|_| None);
        }
        if let Some(index) = self.active.get(key) {
            return Ok(Some(*index));
        }
        if depth >= MAX_CALL_DEPTH {
            return Err(Error::limit("module evaluation depth"));
        }
        let index = self.next_index;
        self.next_index += 1;
        self.active.insert(key.into(), index);
        self.evaluation_stack.push(key.into());

        let module = self.pending.remove(key).expect("linked module");
        let mut ancestor = index;
        for dependency in &module.dependencies {
            if let Some(active_dependency) = self.evaluate(evaluator, dependency, depth + 1)? {
                ancestor = ancestor.min(active_dependency);
            }
        }
        let previous_strict = std::mem::replace(&mut evaluator.strict, true);
        let result = evaluator.statements(&module.body, &module.frame);
        evaluator.strict = previous_strict;
        result?;

        if ancestor != index {
            return Ok(Some(ancestor));
        }

        // Cache a cyclic group only after every member has successfully evaluated.
        while let Some(active) = self.evaluation_stack.pop() {
            let is_root = active == key;
            self.active.remove(&active);
            self.cache_result(evaluator.realm, active, Ok(()));
            if is_root {
                break;
            }
        }
        Ok(None)
    }

    fn cache_result(&mut self, realm: &mut Realm, key: String, result: Result<(), Error>) {
        let exports = self.exports.remove(&key).expect("linked module exports");
        let namespace = self.namespaces.remove(&key);
        realm.modules.insert(
            key,
            ModuleRecord {
                exports,
                namespace,
                result,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_import_resolves_to_the_shared_live_namespace_at_a_checkpoint() {
        let mut realm = Realm::new();
        let entry = "https://example.test/path/entry.js";
        let module = "https://example.test/path/state.js";
        let source = "export let counter = 0; export function inc() { counter++; }";
        let mut resolve = |referrer: &str, specifier: &str| {
            assert_eq!(referrer, entry);
            assert_eq!(specifier, "./state.js");
            Ok((module.to_owned(), source.to_owned()))
        };

        realm
            .eval_with_url(
                "var current, order = ''; function load() {
                    import('./state.js').then(ns => { current = ns; order += 'ready'; });
                    order += 'waiting';
                }",
                entry,
                &mut (),
            )
            .unwrap();
        realm.eval("load()", &mut ()).unwrap();
        let requests = realm.take_dynamic_import_requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].referrer, entry);
        assert_eq!(requests[0].specifier, "./state.js");

        // A static namespace and the asynchronously imported namespace share identity.
        realm
            .evaluate_module(
                entry,
                "import * as staticNamespace from './state.js';",
                &mut (),
                &mut resolve,
            )
            .unwrap();
        let static_namespace = realm.modules[module].namespace.clone().unwrap();
        realm
            .complete_dynamic_import(requests[0].id, Ok((module, source)), &mut (), &mut resolve)
            .unwrap();
        assert_eq!(
            realm.eval("order", &mut ()).unwrap(),
            Value::String("waiting".into())
        );
        assert!(realm.drain_jobs(&mut ()).is_empty());
        assert_eq!(realm.eval("current", &mut ()).unwrap(), static_namespace);
        assert_eq!(
            realm
                .eval("current.inc(); current.counter", &mut ())
                .unwrap(),
            Value::Number(1.0),
        );

        realm.eval("var first = current; load()", &mut ()).unwrap();
        let request = realm.take_dynamic_import_requests().remove(0);
        realm
            .complete_dynamic_import(request.id, Ok((module, "")), &mut (), &mut resolve)
            .unwrap();
        assert!(realm.drain_jobs(&mut ()).is_empty());
        assert_eq!(
            realm.eval("current === first", &mut ()).unwrap(),
            Value::Bool(true)
        );
    }

    #[test]
    fn dynamic_import_is_an_expression_with_the_defining_modules_url() {
        let source = "import('./next.js'); import.meta.url;";
        assert!(crate::module_dependencies(source).unwrap().is_empty());
        let mut realm = Realm::new();
        let entry = "https://example.test/user/page";
        let mut no_dependencies = |_: &str, _: &str| panic!("unexpected static dependency");
        realm
            .evaluate_module_with_url("inline:1", entry, source, &mut (), &mut no_dependencies)
            .unwrap();
        let request = realm.take_dynamic_import_requests().remove(0);
        assert_eq!(request.referrer, entry);
        assert_eq!(request.specifier, "./next.js");
        for invalid in [
            "import()",
            "new import('./next.js')",
            "import('./one', './two')",
        ] {
            assert!(realm.eval(invalid, &mut ()).is_err(), "{invalid}");
        }
    }

    #[test]
    fn dynamic_import_rejects_argument_load_parse_and_execution_failures() {
        let mut realm = Realm::new();
        let mut no_dependencies = |_: &str, _: &str| panic!("unexpected static dependency");
        realm
            .eval(
                "var log = [];
                 function fail() { throw 'specifier'; }
                 import(fail()).catch(error => log.push(error));
                 import('./missing.js').catch(error => log.push(error.name));
                 import('./invalid.js').catch(error => log.push(error.name));
                 import('./throws.js').catch(error => log.push(error));
                 log.push('sync');",
                &mut (),
            )
            .unwrap();
        let requests = realm.take_dynamic_import_requests();
        assert_eq!(requests.len(), 3);
        realm
            .complete_dynamic_import(
                requests[0].id,
                Err("module load failed".into()),
                &mut (),
                &mut no_dependencies,
            )
            .unwrap();
        realm
            .complete_dynamic_import(
                requests[1].id,
                Ok(("https://example.test/invalid.js", "export const Broken;")),
                &mut (),
                &mut no_dependencies,
            )
            .unwrap();
        realm
            .complete_dynamic_import(
                requests[2].id,
                Ok(("https://example.test/throws.js", "throw 'module';")),
                &mut (),
                &mut no_dependencies,
            )
            .unwrap();
        assert!(realm.drain_jobs(&mut ()).is_empty());
        assert_eq!(
            realm
                .eval(
                    "log.length === 5 && log[0] === 'sync' && log[1] === 'specifier'
                     && log[2] === 'TypeError' && log[3] === 'SyntaxError' && log[4] === 'module'",
                    &mut (),
                )
                .unwrap(),
            Value::Bool(true),
        );
    }
}
