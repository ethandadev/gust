// Iterator helpers (the global `Iterator`, its prototype methods and `Iterator.from`) and
// `Array.fromAsync`, written in JavaScript. Evaluated once per Realm after prelude.js, while
// the temporary `__gust*` hooks are still available.
(function () {
  'use strict';
  const defineGlobal = __gustDefineGlobal;
  const defineProperty = Object.defineProperty;
  const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
  const getPrototypeOf = Object.getPrototypeOf;
  const apply = Reflect.apply;
  const MAX_SAFE = 9007199254740991;

  function isObject(value) {
    return (typeof value === 'object' && value !== null) || typeof value === 'function';
  }
  function isCallable(value) {
    return typeof value === 'function';
  }
  function install(target, methods) {
    for (const key of Reflect.ownKeys(methods)) {
      defineProperty(target, key, {
        value: methods[key], writable: true, enumerable: false, configurable: true,
      });
    }
  }
  function createDataProperty(target, key, value) {
    defineProperty(target, key, { value, writable: true, enumerable: true, configurable: true });
  }
  function toIntegerOrInfinity(value) {
    const number = +value;
    if (number !== number) return 0;
    return Math.trunc(number) + 0;
  }

  // ---- Iterator records -----------------------------------------------------------
  const IteratorPrototype = getPrototypeOf(getPrototypeOf([][Symbol.iterator]()));
  function getIteratorDirect(object) {
    return { iterator: object, next: object.next, done: false };
  }
  // IteratorStepValue: the next value, or the `DONE` marker.
  const DONE = { done: true };
  function stepValue(record) {
    let result;
    try {
      result = apply(record.next, record.iterator, []);
      if (!isObject(result)) throw new TypeError('iterator result is not an object');
      if (result.done) {
        record.done = true;
        return DONE;
      }
      return result.value;
    } catch (error) {
      record.done = true;
      throw error;
    }
  }
  // IteratorClose for a normal completion: errors from `return` propagate.
  function closeNormally(record) {
    const method = record.iterator.return;
    if (method === undefined || method === null) return;
    const result = apply(method, record.iterator, []);
    if (!isObject(result)) throw new TypeError('iterator return result is not an object');
  }
  // IteratorClose for a throw completion: errors from `return` are swallowed.
  function closeAfterThrow(record, error) {
    try {
      const method = record.iterator.return;
      if (method !== undefined && method !== null) apply(method, record.iterator, []);
    } catch (ignored) {
      void ignored;
    }
    throw error;
  }
  function getIteratorFlattenable(value, allowStrings) {
    if (!isObject(value)) {
      if (!allowStrings || typeof value !== 'string') {
        throw new TypeError('value is not an iterable object');
      }
    }
    const method = value[Symbol.iterator];
    let iterator;
    if (method === undefined || method === null) {
      iterator = value;
    } else {
      iterator = apply(method, value, []);
    }
    if (!isObject(iterator)) throw new TypeError('iterator is not an object');
    return getIteratorDirect(iterator);
  }

  // ---- The Iterator constructor ----------------------------------------------------------
  function Iterator() {
    if (new.target === undefined || new.target === Iterator) {
      throw new TypeError('Abstract class Iterator not directly constructable');
    }
    const prototype = new.target.prototype;
    return Object.create(isObject(prototype) ? prototype : IteratorPrototype);
  }
  defineProperty(Iterator, 'prototype', {
    value: IteratorPrototype, writable: false, enumerable: false, configurable: false,
  });

  // `constructor` and @@toStringTag are accessors so that assigning to them on a derived
  // object defines an own property instead of changing the shared prototype.
  function setterThatIgnoresPrototypeProperties(thisValue, home, key, value) {
    if (!isObject(thisValue)) throw new TypeError('receiver is not an object');
    if (thisValue === home) throw new TypeError('cannot assign to the prototype itself');
    if (getOwnPropertyDescriptor(thisValue, key) === undefined) {
      createDataProperty(thisValue, key, value);
    } else {
      thisValue[key] = value;
    }
  }
  function defineWeirdAccessor(key, getValue) {
    const holder = {
      get [key]() { return getValue(); },
      set [key](value) { setterThatIgnoresPrototypeProperties(this, IteratorPrototype, key, value); },
    };
    const descriptor = getOwnPropertyDescriptor(holder, key);
    descriptor.enumerable = false;
    descriptor.configurable = true;
    defineProperty(IteratorPrototype, key, descriptor);
  }
  defineWeirdAccessor(Symbol.toStringTag, () => 'Iterator');
  defineWeirdAccessor('constructor', () => Iterator);

  // ---- Iterator helper objects ------------------------------------------------------------------
  const IteratorHelperPrototype = Object.create(IteratorPrototype);
  const helperStates = new WeakMap();
  function createHelper(underlying, step, onReturn) {
    const helper = Object.create(IteratorHelperPrototype);
    helperStates.set(helper, { underlying, step, onReturn, state: 'start' });
    return helper;
  }
  function helperState(value) {
    const state = isObject(value) ? helperStates.get(value) : undefined;
    if (state === undefined) throw new TypeError('not an Iterator Helper object');
    return state;
  }
  install(IteratorHelperPrototype, {
    next() {
      const state = helperState(this);
      if (state.state === 'running') throw new TypeError('Iterator Helper is already running');
      if (state.state === 'done') return { value: undefined, done: true };
      state.state = 'running';
      let result;
      try {
        result = state.step();
      } catch (error) {
        state.state = 'done';
        throw error;
      }
      if (result === DONE) {
        state.state = 'done';
        return { value: undefined, done: true };
      }
      state.state = 'yield';
      return { value: result, done: false };
    },
    return() {
      const state = helperState(this);
      if (state.state === 'running') throw new TypeError('Iterator Helper is already running');
      if (state.state === 'done') return { value: undefined, done: true };
      const wasStarted = state.state === 'yield';
      state.state = 'done';
      if (wasStarted && state.onReturn !== undefined) state.onReturn();
      else closeNormally(state.underlying);
      return { value: undefined, done: true };
    },
  });
  defineProperty(IteratorHelperPrototype, Symbol.toStringTag, {
    value: 'Iterator Helper', writable: false, enumerable: false, configurable: true,
  });

  function requireObject(value, method) {
    if (!isObject(value)) throw new TypeError('Iterator.prototype.' + method + ' called on non-object');
  }
  function requireCallable(value, method) {
    if (!isCallable(value)) throw new TypeError('Iterator.prototype.' + method + ' argument is not callable');
  }
  function toLimit(limit) {
    const number = +limit;
    if (number !== number) throw new RangeError('limit must be a number');
    const integer = toIntegerOrInfinity(number);
    if (integer < 0) throw new RangeError('limit must be non-negative');
    return integer;
  }

  install(IteratorPrototype, {
    map(mapper) {
      requireObject(this, 'map');
      requireCallable(mapper, 'map');
      const record = getIteratorDirect(this);
      let counter = 0;
      return createHelper(record, () => {
        const value = stepValue(record);
        if (value === DONE) return DONE;
        try {
          return mapper(value, counter++);
        } catch (error) {
          return closeAfterThrow(record, error);
        }
      });
    },
    filter(predicate) {
      requireObject(this, 'filter');
      requireCallable(predicate, 'filter');
      const record = getIteratorDirect(this);
      let counter = 0;
      return createHelper(record, () => {
        for (;;) {
          const value = stepValue(record);
          if (value === DONE) return DONE;
          let selected;
          try {
            selected = predicate(value, counter++);
          } catch (error) {
            return closeAfterThrow(record, error);
          }
          if (selected) return value;
        }
      });
    },
    take(limit) {
      requireObject(this, 'take');
      let remaining = toLimit(limit);
      const record = getIteratorDirect(this);
      return createHelper(record, () => {
        if (remaining === 0) {
          closeNormally(record);
          return DONE;
        }
        if (remaining !== Infinity) remaining--;
        return stepValue(record);
      });
    },
    drop(limit) {
      requireObject(this, 'drop');
      let remaining = toLimit(limit);
      const record = getIteratorDirect(this);
      return createHelper(record, () => {
        while (remaining > 0) {
          if (remaining !== Infinity) remaining--;
          if (stepValue(record) === DONE) return DONE;
        }
        return stepValue(record);
      });
    },
    flatMap(mapper) {
      requireObject(this, 'flatMap');
      requireCallable(mapper, 'flatMap');
      const record = getIteratorDirect(this);
      let counter = 0;
      let inner = null;
      const helper = createHelper(record, () => {
        for (;;) {
          if (inner !== null) {
            let value;
            try {
              value = stepValue(inner);
            } catch (error) {
              return closeAfterThrow(record, error);
            }
            if (value !== DONE) return value;
            inner = null;
            continue;
          }
          const value = stepValue(record);
          if (value === DONE) return DONE;
          try {
            inner = getIteratorFlattenable(mapper(value, counter++), false);
          } catch (error) {
            return closeAfterThrow(record, error);
          }
        }
      }, () => {
        if (inner !== null) {
          try {
            closeNormally(inner);
          } catch (error) {
            return closeAfterThrow(record, error);
          }
        }
        closeNormally(record);
        return undefined;
      });
      return helper;
    },
    reduce(reducer, ...initial) {
      requireObject(this, 'reduce');
      requireCallable(reducer, 'reduce');
      const record = getIteratorDirect(this);
      let accumulator;
      let counter = 0;
      if (initial.length === 0) {
        accumulator = stepValue(record);
        if (accumulator === DONE) throw new TypeError('Reduce of empty iterator with no initial value');
        counter = 1;
      } else {
        accumulator = initial[0];
      }
      for (;;) {
        const value = stepValue(record);
        if (value === DONE) return accumulator;
        try {
          accumulator = reducer(accumulator, value, counter++);
        } catch (error) {
          return closeAfterThrow(record, error);
        }
      }
    },
    toArray() {
      requireObject(this, 'toArray');
      const record = getIteratorDirect(this);
      const items = [];
      for (;;) {
        const value = stepValue(record);
        if (value === DONE) return items;
        items.push(value);
      }
    },
    forEach(callback) {
      requireObject(this, 'forEach');
      requireCallable(callback, 'forEach');
      const record = getIteratorDirect(this);
      let counter = 0;
      for (;;) {
        const value = stepValue(record);
        if (value === DONE) return undefined;
        try {
          callback(value, counter++);
        } catch (error) {
          closeAfterThrow(record, error);
        }
      }
    },
    some(predicate) {
      requireObject(this, 'some');
      requireCallable(predicate, 'some');
      const record = getIteratorDirect(this);
      let counter = 0;
      for (;;) {
        const value = stepValue(record);
        if (value === DONE) return false;
        let result;
        try {
          result = predicate(value, counter++);
        } catch (error) {
          return closeAfterThrow(record, error);
        }
        if (result) {
          closeNormally(record);
          return true;
        }
      }
    },
    every(predicate) {
      requireObject(this, 'every');
      requireCallable(predicate, 'every');
      const record = getIteratorDirect(this);
      let counter = 0;
      for (;;) {
        const value = stepValue(record);
        if (value === DONE) return true;
        let result;
        try {
          result = predicate(value, counter++);
        } catch (error) {
          return closeAfterThrow(record, error);
        }
        if (!result) {
          closeNormally(record);
          return false;
        }
      }
    },
    find(predicate) {
      requireObject(this, 'find');
      requireCallable(predicate, 'find');
      const record = getIteratorDirect(this);
      let counter = 0;
      for (;;) {
        const value = stepValue(record);
        if (value === DONE) return undefined;
        let result;
        try {
          result = predicate(value, counter++);
        } catch (error) {
          return closeAfterThrow(record, error);
        }
        if (result) {
          closeNormally(record);
          return value;
        }
      }
    },
  });

  // ---- Iterator.from -----------------------------------------------------------------------------------
  const WrapForValidIteratorPrototype = Object.create(IteratorPrototype);
  const wrapped = new WeakMap();
  install(WrapForValidIteratorPrototype, {
    next() {
      const record = isObject(this) ? wrapped.get(this) : undefined;
      if (record === undefined) throw new TypeError('not a wrapped iterator');
      return apply(record.next, record.iterator, []);
    },
    return() {
      const record = isObject(this) ? wrapped.get(this) : undefined;
      if (record === undefined) throw new TypeError('not a wrapped iterator');
      const method = record.iterator.return;
      if (method === undefined || method === null) return { value: undefined, done: true };
      return apply(method, record.iterator, []);
    },
  });
  install(Iterator, {
    from(value) {
      const record = getIteratorFlattenable(value, true);
      if (IteratorPrototype.isPrototypeOf(record.iterator)) return record.iterator;
      const wrapper = Object.create(WrapForValidIteratorPrototype);
      wrapped.set(wrapper, record);
      return wrapper;
    },
  });
  defineGlobal('Iterator', Iterator);

  // ---- Array.fromAsync -------------------------------------------------------------------------------------------
  function isConstructor(value) {
    if (typeof value !== 'function') return false;
    try {
      Reflect.construct(Object, [], value);
      return true;
    } catch (error) {
      void error;
      return false;
    }
  }
  function getMethod(object, key) {
    const method = object[key];
    if (method === undefined || method === null) return undefined;
    if (!isCallable(method)) throw new TypeError('property is not a function');
    return method;
  }
  install(Array, {
    fromAsync(asyncItems, ...rest) {
      const C = this;
      const [mapfn, thisArg] = rest;
      return (async () => {
        const mapping = mapfn !== undefined;
        if (mapping && !isCallable(mapfn)) throw new TypeError('mapfn is not a function');
        const usingAsync = getMethod(asyncItems, Symbol.asyncIterator);
        const usingSync = usingAsync === undefined ? getMethod(asyncItems, Symbol.iterator) : undefined;
        if (usingAsync !== undefined || usingSync !== undefined) {
          const A = isConstructor(C) ? new C() : [];
          const iterator = apply(usingAsync !== undefined ? usingAsync : usingSync, asyncItems, []);
          if (!isObject(iterator)) throw new TypeError('iterator is not an object');
          const next = iterator.next;
          const close = async () => {
            try {
              const method = iterator.return;
              if (method !== undefined && method !== null) {
                const result = apply(method, iterator, []);
                if (usingAsync !== undefined) await result;
              }
            } catch (ignored) {
              void ignored;
            }
          };
          let k = 0;
          for (;;) {
            let result = apply(next, iterator, []);
            if (usingAsync !== undefined) result = await result;
            if (!isObject(result)) throw new TypeError('iterator result is not an object');
            if (result.done) {
              A.length = k;
              return A;
            }
            let value = result.value;
            try {
              if (usingAsync === undefined) value = await value;
              if (mapping) value = await mapfn.call(thisArg, value, k);
              createDataProperty(A, k, value);
            } catch (error) {
              await close();
              throw error;
            }
            k++;
          }
        }
        const arrayLike = Object(asyncItems);
        const length = Math.min(Math.max(toIntegerOrInfinity(arrayLike.length), 0), MAX_SAFE);
        const A = isConstructor(C) ? new C(length) : new Array(length);
        for (let k = 0; k < length; k++) {
          let value = await arrayLike[k];
          if (mapping) value = await mapfn.call(thisArg, value, k);
          createDataProperty(A, k, value);
        }
        A.length = length;
        return A;
      })();
    },
  });
})();
