//! Proxy exotic objects: the `Proxy` constructor, `Proxy.revocable`, and the trap
//! dispatch used by property access, `in`, `delete`, calls and the Object/Reflect builtins.
//! Invariant checks against the target are not enforced.

use super::*;

impl Evaluator<'_> {
    /// `(target, handler)` when `id` is a proxy; using a revoked proxy is a TypeError.
    pub(super) fn proxy_ref(&self, id: ObjectId) -> Result<Option<(ObjectId, ObjectId)>, Error> {
        let index = self.realm.check_object(id)?;
        match &self.realm.objects[index].kind {
            ObjectKind::Proxy {
                target, handler, ..
            } => match (target, handler) {
                (Some(target), Some(handler)) => Ok(Some((*target, *handler))),
                _ => Err(Error::type_error(
                    "cannot perform an operation on a revoked proxy",
                )),
            },
            _ => Ok(None),
        }
    }

    /// The proxy parts of `value` when it is a live proxy object.
    pub(super) fn proxy_of(
        &self,
        value: &Value,
    ) -> Result<Option<(ObjectId, ObjectId, ObjectId)>, Error> {
        match value {
            Value::Object(id) => Ok(self
                .proxy_ref(*id)?
                .map(|(target, handler)| (*id, target, handler))),
            _ => Ok(None),
        }
    }

    /// A property key as the value handed to traps: a symbol or a string.
    pub(super) fn key_value(&self, name: &str) -> Value {
        symbol_from_name(name)
            .and_then(|symbol| self.realm.symbol_keys.get(&symbol).cloned())
            .unwrap_or_else(|| Value::String(name.to_owned()))
    }

    fn trap(&mut self, handler: ObjectId, name: &str) -> Result<Option<Value>, Error> {
        let trap = self.get_property(&Value::Object(handler), name)?;
        match trap {
            Value::Undefined | Value::Null => Ok(None),
            trap if self.is_callable(&trap) => Ok(Some(trap)),
            _ => Err(Error::type_error(format_args!(
                "proxy trap {name} is not a function"
            ))),
        }
    }

    pub(super) fn proxy_create(&mut self, args: &[Value]) -> Result<Value, Error> {
        let (Some(Value::Object(target)), Some(Value::Object(handler))) =
            (args.first(), args.get(1))
        else {
            return Err(Error::type_error(
                "Proxy target and handler must be objects",
            ));
        };
        let (target, handler) = (*target, *handler);
        let callable = self.is_callable(&Value::Object(target));
        let constructor = self.is_constructor(&Value::Object(target));
        self.realm.new_object(ObjectKind::Proxy {
            target: Some(target),
            handler: Some(handler),
            callable,
            constructor,
        })
    }

    pub(super) fn proxy_revocable(&mut self, args: &[Value]) -> Result<Value, Error> {
        let proxy = self.proxy_create(args)?;
        let Value::Object(id) = &proxy else {
            unreachable!()
        };
        let revoke = self.realm.new_object(ObjectKind::ProxyRevoker(Some(*id)))?;
        let result = self.realm.new_object(ObjectKind::Ordinary)?;
        self.define_data(&result, &Value::String("proxy".into()), proxy, true)?;
        self.define_data(&result, &Value::String("revoke".into()), revoke, true)?;
        Ok(result)
    }

    pub(super) fn proxy_revoke(&mut self, revoker: ObjectId) -> Result<Value, Error> {
        let index = self.realm.check_object(revoker)?;
        let proxy = match &mut self.realm.objects[index].kind {
            ObjectKind::ProxyRevoker(slot) => slot.take(),
            _ => None,
        };
        if let Some(proxy) = proxy {
            let index = self.realm.check_object(proxy)?;
            if let ObjectKind::Proxy {
                target, handler, ..
            } = &mut self.realm.objects[index].kind
            {
                *target = None;
                *handler = None;
            }
        }
        Ok(Value::Undefined)
    }

    pub(super) fn proxy_get(
        &mut self,
        proxy: ObjectId,
        target: ObjectId,
        handler: ObjectId,
        key: &str,
    ) -> Result<Value, Error> {
        match self.trap(handler, "get")? {
            Some(trap) => {
                let key = self.key_value(key);
                self.invoke(
                    trap,
                    Value::Object(handler),
                    &[Value::Object(target), key, Value::Object(proxy)],
                )
            }
            None => self.get_property(&Value::Object(target), key),
        }
    }

    pub(super) fn proxy_set(
        &mut self,
        proxy: ObjectId,
        target: ObjectId,
        handler: ObjectId,
        key: &str,
        value: Value,
    ) -> Result<(), Error> {
        match self.trap(handler, "set")? {
            Some(trap) => {
                let key_value = self.key_value(key);
                let accepted = self.invoke(
                    trap,
                    Value::Object(handler),
                    &[
                        Value::Object(target),
                        key_value,
                        value,
                        Value::Object(proxy),
                    ],
                )?;
                if !accepted.is_truthy() {
                    return Err(Error::readonly(format_args!(
                        "proxy set trap returned falsish for property {key}"
                    )));
                }
                Ok(())
            }
            None => self.set_property(&Value::Object(target), key, value),
        }
    }

    pub(super) fn proxy_has(
        &mut self,
        target: ObjectId,
        handler: ObjectId,
        key: &str,
    ) -> Result<bool, Error> {
        match self.trap(handler, "has")? {
            Some(trap) => {
                let key = self.key_value(key);
                Ok(self
                    .invoke(trap, Value::Object(handler), &[Value::Object(target), key])?
                    .is_truthy())
            }
            None => self.has_property(&Value::Object(target), key),
        }
    }

    pub(super) fn proxy_delete(
        &mut self,
        target: ObjectId,
        handler: ObjectId,
        key: &str,
    ) -> Result<bool, Error> {
        match self.trap(handler, "deleteProperty")? {
            Some(trap) => {
                let key = self.key_value(key);
                Ok(self
                    .invoke(trap, Value::Object(handler), &[Value::Object(target), key])?
                    .is_truthy())
            }
            None => self.delete_property(&Value::Object(target), key),
        }
    }

    pub(super) fn proxy_get_prototype_of(
        &mut self,
        target: ObjectId,
        handler: ObjectId,
    ) -> Result<Value, Error> {
        match self.trap(handler, "getPrototypeOf")? {
            Some(trap) => {
                let result = self.invoke(trap, Value::Object(handler), &[Value::Object(target)])?;
                if matches!(result, Value::Object(_) | Value::Null) {
                    Ok(result)
                } else {
                    Err(Error::type_error(
                        "getPrototypeOf trap must return an object or null",
                    ))
                }
            }
            None => self.call_builtin(
                Builtin::ObjectGetPrototypeOf,
                Value::Undefined,
                &[Value::Object(target)],
            ),
        }
    }

    pub(super) fn proxy_set_prototype_of(
        &mut self,
        target: ObjectId,
        handler: ObjectId,
        prototype: &Value,
    ) -> Result<(), Error> {
        match self.trap(handler, "setPrototypeOf")? {
            Some(trap) => {
                let accepted = self.invoke(
                    trap,
                    Value::Object(handler),
                    &[Value::Object(target), prototype.clone()],
                )?;
                if accepted.is_truthy() {
                    Ok(())
                } else {
                    Err(Error::type_error("setPrototypeOf trap returned falsish"))
                }
            }
            None => self.set_prototype(&Value::Object(target), prototype),
        }
    }

    pub(super) fn proxy_get_own_property_descriptor(
        &mut self,
        target: ObjectId,
        handler: ObjectId,
        key: &Value,
    ) -> Result<Value, Error> {
        match self.trap(handler, "getOwnPropertyDescriptor")? {
            Some(trap) => {
                let result = self.invoke(
                    trap,
                    Value::Object(handler),
                    &[Value::Object(target), key.clone()],
                )?;
                match result {
                    Value::Object(_) | Value::Undefined => Ok(result),
                    _ => Err(Error::type_error(
                        "getOwnPropertyDescriptor trap must return an object or undefined",
                    )),
                }
            }
            None => self.call_builtin(
                Builtin::ObjectGetOwnPropertyDescriptor,
                Value::Undefined,
                &[Value::Object(target), key.clone()],
            ),
        }
    }

    pub(super) fn proxy_define_property(
        &mut self,
        target: ObjectId,
        handler: ObjectId,
        key: &Value,
        descriptor: &Value,
    ) -> Result<(), Error> {
        match self.trap(handler, "defineProperty")? {
            Some(trap) => {
                let accepted = self.invoke(
                    trap,
                    Value::Object(handler),
                    &[Value::Object(target), key.clone(), descriptor.clone()],
                )?;
                if accepted.is_truthy() {
                    Ok(())
                } else {
                    Err(Error::type_error("defineProperty trap returned falsish"))
                }
            }
            None => self
                .call_builtin(
                    Builtin::ObjectDefineProperty,
                    Value::Undefined,
                    &[Value::Object(target), key.clone(), descriptor.clone()],
                )
                .map(|_| ()),
        }
    }

    /// All own keys (strings then symbols) of an object, running `ownKeys` traps.
    pub(super) fn own_keys_of(&mut self, value: &Value) -> Result<Vec<Value>, Error> {
        self.realize_function_properties(value);
        if let Some((_, target, handler)) = self.proxy_of(value)? {
            return match self.trap(handler, "ownKeys")? {
                Some(trap) => {
                    let result =
                        self.invoke(trap, Value::Object(handler), &[Value::Object(target)])?;
                    let list = self.list_from_array_like(&result)?;
                    for key in &list {
                        if !matches!(key, Value::String(_) | Value::Symbol(..)) {
                            return Err(Error::type_error(
                                "ownKeys trap result must contain only strings and symbols",
                            ));
                        }
                    }
                    Ok(list)
                }
                None => self.own_keys_of(&Value::Object(target)),
            };
        }
        let mut keys = self
            .own_property_names(value)?
            .into_iter()
            .filter(|key| !key.starts_with('\0'))
            .map(Value::String)
            .collect::<Vec<_>>();
        keys.extend(self.own_symbol_keys(value, false)?);
        Ok(keys)
    }

    /// Enumerable own string keys of a proxy, as `Object.keys` reports them.
    pub(super) fn proxy_enumerable_keys(&mut self, value: &Value) -> Result<Vec<String>, Error> {
        let Some((_, target, handler)) = self.proxy_of(value)? else {
            return self.own_keys(value);
        };
        let mut result = Vec::new();
        for key in self.own_keys_of(value)? {
            let Value::String(name) = &key else { continue };
            let descriptor = self.proxy_get_own_property_descriptor(target, handler, &key)?;
            if descriptor != Value::Undefined
                && self.get_property(&descriptor, "enumerable")?.is_truthy()
            {
                result.push(name.clone());
            }
        }
        Ok(result)
    }

    pub(super) fn proxy_call(
        &mut self,
        proxy: ObjectId,
        receiver: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        let Some((target, handler)) = self.proxy_ref(proxy)? else {
            return Err(Error::type_error("value is not callable"));
        };
        match self.trap(handler, "apply")? {
            Some(trap) => {
                let list = self.new_array(args.to_vec())?;
                self.invoke(
                    trap,
                    Value::Object(handler),
                    &[Value::Object(target), receiver, list],
                )
            }
            None => self.invoke(Value::Object(target), receiver, args),
        }
    }

    pub(super) fn proxy_construct(
        &mut self,
        proxy: ObjectId,
        args: &[Value],
        new_target: Value,
    ) -> Result<Value, Error> {
        let Some((target, handler)) = self.proxy_ref(proxy)? else {
            return Err(Error::type_error("value is not a constructor"));
        };
        let new_target = if new_target == Value::Object(proxy) {
            Value::Object(proxy)
        } else {
            new_target
        };
        match self.trap(handler, "construct")? {
            Some(trap) => {
                let list = self.new_array(args.to_vec())?;
                let result = self.invoke(
                    trap,
                    Value::Object(handler),
                    &[Value::Object(target), list, new_target],
                )?;
                if matches!(result, Value::Object(_)) {
                    Ok(result)
                } else {
                    Err(Error::type_error("construct trap must return an object"))
                }
            }
            None => {
                let new_target = if new_target == Value::Object(proxy) {
                    Value::Object(target)
                } else {
                    new_target
                };
                self.construct_with(Value::Object(target), args, new_target)
            }
        }
    }
}
