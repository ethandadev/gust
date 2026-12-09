// Standard-library pieces written in JavaScript itself. Evaluated once per Realm.
// `__gustDefineGlobal` is a temporary hook that the realm removes afterwards.
(function () {
  'use strict';
  const defineGlobal = __gustDefineGlobal;
  const defineProperty = Object.defineProperty;
  const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
  const apply = Reflect.apply;
  const ownKeys = Reflect.ownKeys;
  const MAX_SAFE = 9007199254740991;

  function isObject(value) {
    return (typeof value === 'object' && value !== null) || typeof value === 'function';
  }
  function isCallable(value) {
    return typeof value === 'function';
  }
  function toIntegerOrInfinity(value) {
    const number = +value;
    if (number !== number) return 0;
    return Math.trunc(number) + 0;
  }
  function toLength(value) {
    const length = toIntegerOrInfinity(value);
    return length <= 0 ? 0 : Math.min(length, MAX_SAFE);
  }
  function toObject(value) {
    if (value === undefined || value === null) {
      throw new TypeError('cannot convert undefined or null to object');
    }
    return Object(value);
  }
  function toPropertyKey(value) {
    return ownKeys({ [value]: 0 })[0];
  }
  function requireCoercible(value, method) {
    if (value === undefined || value === null) {
      throw new TypeError(method + ' called on null or undefined');
    }
  }
  function install(target, methods) {
    for (const key of ownKeys(methods)) {
      defineProperty(target, key, {
        value: methods[key],
        writable: true,
        enumerable: false,
        configurable: true,
      });
    }
  }
  function tag(target, name) {
    defineProperty(target, Symbol.toStringTag, {
      value: name,
      writable: false,
      enumerable: false,
      configurable: true,
    });
  }

  // ---- Array -----------------------------------------------------------
  install(Array.prototype, {
    toReversed() {
      const O = toObject(this);
      const length = toLength(O.length);
      const A = new Array(length);
      for (let k = 0; k < length; k++) A[k] = O[length - k - 1];
      return A;
    },
    toSorted(comparefn) {
      if (comparefn !== undefined && !isCallable(comparefn)) {
        throw new TypeError('comparator must be a function');
      }
      const O = toObject(this);
      const length = toLength(O.length);
      const A = new Array(length);
      for (let k = 0; k < length; k++) A[k] = O[k];
      return apply(Array.prototype.sort, A, [comparefn]);
    },
    toSpliced(start, skipCount, ...items) {
      const O = toObject(this);
      const length = toLength(O.length);
      const relativeStart = toIntegerOrInfinity(start);
      const actualStart =
        relativeStart === -Infinity
          ? 0
          : relativeStart < 0
            ? Math.max(length + relativeStart, 0)
            : Math.min(relativeStart, length);
      let actualSkip;
      if (arguments.length === 0) actualSkip = 0;
      else if (arguments.length === 1) actualSkip = length - actualStart;
      else {
        actualSkip = Math.min(Math.max(toIntegerOrInfinity(skipCount), 0), length - actualStart);
      }
      const newLength = length + items.length - actualSkip;
      if (newLength > MAX_SAFE) throw new TypeError('array length exceeds the safe integer range');
      const A = new Array(newLength);
      let i = 0;
      let r = actualStart + actualSkip;
      while (i < actualStart) {
        A[i] = O[i];
        i++;
      }
      for (const item of items) A[i++] = item;
      while (i < newLength) A[i++] = O[r++];
      return A;
    },
    with(index, value) {
      const O = toObject(this);
      const length = toLength(O.length);
      const relativeIndex = toIntegerOrInfinity(index);
      const actualIndex = relativeIndex >= 0 ? relativeIndex : length + relativeIndex;
      if (actualIndex >= length || actualIndex < 0) throw new RangeError('invalid index');
      const A = new Array(length);
      for (let k = 0; k < length; k++) A[k] = k === actualIndex ? value : O[k];
      return A;
    },
  });

  // ---- Object / Map grouping and legacy accessors ------------------------
  function groupBy(items, callback, coerceKey) {
    requireCoercible(items, 'groupBy');
    if (!isCallable(callback)) throw new TypeError('callback is not a function');
    const groups = [];
    let k = 0;
    for (const value of items) {
      const key = coerceKey(callback(value, k));
      let group;
      for (const candidate of groups) {
        if (candidate.key === key || (key !== key && candidate.key !== candidate.key)) {
          group = candidate;
          break;
        }
      }
      if (group === undefined) {
        group = { key, items: [] };
        groups.push(group);
      }
      group.items.push(value);
      k++;
    }
    return groups;
  }
  install(Object, {
    groupBy(items, callback) {
      const groups = groupBy(items, callback, toPropertyKey);
      const result = Object.create(null);
      for (const group of groups) {
        defineProperty(result, group.key, {
          value: group.items,
          writable: true,
          enumerable: true,
          configurable: true,
        });
      }
      return result;
    },
  });
  install(Map, {
    groupBy(items, callback) {
      const groups = groupBy(items, callback, (key) => (key === 0 ? 0 : key));
      const result = new Map();
      for (const group of groups) Map.prototype.set.call(result, group.key, group.items);
      return result;
    },
  });
  install(Object.prototype, {
    __defineGetter__(P, getter) {
      const O = toObject(this);
      if (!isCallable(getter)) throw new TypeError('getter is not a function');
      defineProperty(O, toPropertyKey(P), { get: getter, enumerable: true, configurable: true });
    },
    __defineSetter__(P, setter) {
      const O = toObject(this);
      if (!isCallable(setter)) throw new TypeError('setter is not a function');
      defineProperty(O, toPropertyKey(P), { set: setter, enumerable: true, configurable: true });
    },
    __lookupGetter__(P) {
      let O = toObject(this);
      const key = toPropertyKey(P);
      while (O !== null) {
        const desc = getOwnPropertyDescriptor(O, key);
        if (desc !== undefined) return desc.get;
        O = Object.getPrototypeOf(O);
      }
      return undefined;
    },
    __lookupSetter__(P) {
      let O = toObject(this);
      const key = toPropertyKey(P);
      while (O !== null) {
        const desc = getOwnPropertyDescriptor(O, key);
        if (desc !== undefined) return desc.set;
        O = Object.getPrototypeOf(O);
      }
      return undefined;
    },
  });

  // ---- Map / WeakMap upsert ---------------------------------------------
  for (const [constructor, hasKey, getKey, setKey] of [
    [Map, Map.prototype.has, Map.prototype.get, Map.prototype.set],
    [WeakMap, WeakMap.prototype.has, WeakMap.prototype.get, WeakMap.prototype.set],
  ]) {
    install(constructor.prototype, {
      getOrInsert(key, value) {
        apply(hasKey, this, [key]);
        if (constructor === WeakMap && !canBeHeldWeakly(key)) {
          throw new TypeError('invalid WeakMap key');
        }
        if (apply(hasKey, this, [key])) return apply(getKey, this, [key]);
        if (constructor === Map && key === 0) key = 0;
        apply(setKey, this, [key, value]);
        return value;
      },
      getOrInsertComputed(key, callbackfn) {
        apply(hasKey, this, [key]);
        if (constructor === WeakMap && !canBeHeldWeakly(key)) {
          throw new TypeError('invalid WeakMap key');
        }
        if (!isCallable(callbackfn)) throw new TypeError('callback is not a function');
        if (apply(hasKey, this, [key])) return apply(getKey, this, [key]);
        const value = callbackfn(key);
        if (constructor === Map && key === 0) key = 0;
        apply(setKey, this, [key, value]);
        return value;
      },
    });
  }

  // ---- String ----------------------------------------------------------
  install(String, {
    raw(template, ...substitutions) {
      const cooked = toObject(template);
      const literals = toObject(cooked.raw);
      const length = toLength(literals.length);
      if (length <= 0) return '';
      let result = '';
      for (let i = 0; ; i++) {
        result += `${literals[i]}`;
        if (i + 1 === length) return result;
        if (i < substitutions.length) result += `${substitutions[i]}`;
      }
    },
  });
  install(String.prototype, {
    isWellFormed() {
      requireCoercible(this, 'String.prototype.isWellFormed');
      `${this}`;
      return true;
    },
    toWellFormed() {
      requireCoercible(this, 'String.prototype.toWellFormed');
      return `${this}`;
    },
  });
  function createHTML(string, tagName, attribute, value) {
    requireCoercible(string, 'String.prototype.' + tagName);
    let result = '<' + tagName;
    if (attribute !== '') {
      result += ' ' + attribute + '="' + `${value}`.replace(/"/g, '&quot;') + '"';
    }
    return result + '>' + `${string}` + '</' + tagName + '>';
  }
  const html = {
    anchor(name) { return createHTML(this, 'a', 'name', name); },
    big() { return createHTML(this, 'big', '', ''); },
    blink() { return createHTML(this, 'blink', '', ''); },
    bold() { return createHTML(this, 'b', '', ''); },
    fixed() { return createHTML(this, 'tt', '', ''); },
    fontcolor(color) { return createHTML(this, 'font', 'color', color); },
    fontsize(size) { return createHTML(this, 'font', 'size', size); },
    italics() { return createHTML(this, 'i', '', ''); },
    link(url) { return createHTML(this, 'a', 'href', url); },
    small() { return createHTML(this, 'small', '', ''); },
    strike() { return createHTML(this, 'strike', '', ''); },
    sub() { return createHTML(this, 'sub', '', ''); },
    sup() { return createHTML(this, 'sup', '', ''); },
  };
  install(String.prototype, html);

  // ---- Set ------------------------------------------------------------
  const setPrototype = Set.prototype;
  const setHas = setPrototype.has;
  const setAdd = setPrototype.add;
  const setDelete = setPrototype.delete;
  const setValues = setPrototype.values;
  function setSize(set) {
    apply(setHas, set, [undefined]);
    return set.size;
  }

  function getSetRecord(obj) {
    if (!isObject(obj)) throw new TypeError('set-like argument must be an object');
    const numSize = +obj.size;
    if (numSize !== numSize) throw new TypeError('set-like size is not a number');
    const size = toIntegerOrInfinity(numSize);
    if (size < 0) throw new RangeError('set-like size is negative');
    const has = obj.has;
    if (!isCallable(has)) throw new TypeError('set-like has is not a function');
    const keys = obj.keys;
    if (!isCallable(keys)) throw new TypeError('set-like keys is not a function');
    return { set: obj, size, has, keys };
  }
  function* members(set) {
    const iterator = apply(setValues, set, []);
    for (;;) {
      const step = iterator.next();
      if (step.done) return;
      yield step.value;
    }
  }
  function openKeys(record) {
    const iterator = apply(record.keys, record.set, []);
    if (!isObject(iterator)) throw new TypeError('keys() did not return an object');
    return { iterator, next: iterator.next };
  }
  const DONE = {};
  function nextKey(opened) {
    const step = apply(opened.next, opened.iterator, []);
    if (!isObject(step)) throw new TypeError('iterator result is not an object');
    if (step.done) return DONE;
    const value = step.value;
    return value === 0 ? 0 : value;
  }
  function closeKeys(opened) {
    const returned = opened.iterator.return;
    if (returned !== undefined && returned !== null) {
      const result = apply(returned, opened.iterator, []);
      if (!isObject(result)) throw new TypeError('iterator return result is not an object');
    }
  }
  function otherHas(record, value) {
    return !!apply(record.has, record.set, [value]);
  }
  function copy(set) {
    const result = new Set();
    for (const value of members(set)) apply(setAdd, result, [value]);
    return result;
  }
  install(setPrototype, {
    union(other) {
      setSize(this);
      const record = getSetRecord(other);
      const opened = openKeys(record);
      const result = copy(this);
      for (let next = nextKey(opened); next !== DONE; next = nextKey(opened)) {
        apply(setAdd, result, [next]);
      }
      return result;
    },
    intersection(other) {
      const thisSize = setSize(this);
      const record = getSetRecord(other);
      const result = new Set();
      if (thisSize <= record.size) {
        for (const value of members(this)) {
          if (otherHas(record, value)) apply(setAdd, result, [value]);
        }
      } else {
        const opened = openKeys(record);
        for (let next = nextKey(opened); next !== DONE; next = nextKey(opened)) {
          if (apply(setHas, this, [next])) apply(setAdd, result, [next]);
        }
      }
      return result;
    },
    difference(other) {
      const thisSize = setSize(this);
      const record = getSetRecord(other);
      const result = copy(this);
      if (thisSize <= record.size) {
        for (const value of members(this)) {
          if (otherHas(record, value)) apply(setDelete, result, [value]);
        }
      } else {
        const opened = openKeys(record);
        for (let next = nextKey(opened); next !== DONE; next = nextKey(opened)) {
          apply(setDelete, result, [next]);
        }
      }
      return result;
    },
    symmetricDifference(other) {
      setSize(this);
      const record = getSetRecord(other);
      const opened = openKeys(record);
      const result = copy(this);
      for (let next = nextKey(opened); next !== DONE; next = nextKey(opened)) {
        if (apply(setHas, this, [next])) apply(setDelete, result, [next]);
        else apply(setAdd, result, [next]);
      }
      return result;
    },
    isSubsetOf(other) {
      const thisSize = setSize(this);
      const record = getSetRecord(other);
      if (thisSize > record.size) return false;
      for (const value of members(this)) {
        if (!otherHas(record, value)) return false;
      }
      return true;
    },
    isSupersetOf(other) {
      const thisSize = setSize(this);
      const record = getSetRecord(other);
      if (thisSize < record.size) return false;
      const opened = openKeys(record);
      for (let next = nextKey(opened); next !== DONE; next = nextKey(opened)) {
        if (!apply(setHas, this, [next])) {
          closeKeys(opened);
          return false;
        }
      }
      return true;
    },
    isDisjointFrom(other) {
      const thisSize = setSize(this);
      const record = getSetRecord(other);
      if (thisSize <= record.size) {
        for (const value of members(this)) {
          if (otherHas(record, value)) return false;
        }
      } else {
        const opened = openKeys(record);
        for (let next = nextKey(opened); next !== DONE; next = nextKey(opened)) {
          if (apply(setHas, this, [next])) {
            closeKeys(opened);
            return false;
          }
        }
      }
      return true;
    },
    entries() {
      setSize(this);
      const source = members(this);
      return (function* () {
        for (const value of source) yield [value, value];
      })();
    },
  });

  // ---- AggregateError ------------------------------------------------------
  function AggregateError(errors, message, options) {
    const error = Reflect.construct(
      Error,
      message === undefined ? [] : [message, options],
      new.target === undefined ? AggregateError : new.target,
    );
    if (message === undefined && isObject(options) && 'cause' in options) {
      defineProperty(error, 'cause', { value: options.cause, writable: true, enumerable: false, configurable: true });
    }
    const list = [];
    for (const item of errors) list.push(item);
    defineProperty(error, 'errors', { value: list, writable: true, enumerable: false, configurable: true });
    return error;
  }
  defineProperty(AggregateError, 'length', { value: 2, configurable: true });
  Object.setPrototypeOf(AggregateError, Error);
  defineProperty(AggregateError, 'prototype', {
    value: Object.create(Error.prototype),
    writable: false,
    enumerable: false,
    configurable: false,
  });
  install(AggregateError.prototype, { constructor: AggregateError, name: 'AggregateError', message: '' });
  defineGlobal('AggregateError', AggregateError);

  // ---- Promise ----------------------------------------------------------
  function requireConstructor(C) {
    if (!isObject(C)) throw new TypeError('Promise method called on a non-object');
  }
  install(Promise, {
    withResolvers() {
      requireConstructor(this);
      let resolve;
      let reject;
      const promise = new this((a, b) => {
        resolve = a;
        reject = b;
      });
      return { promise, resolve, reject };
    },
    try(callback, ...args) {
      requireConstructor(this);
      return new this((resolve) => resolve(callback(...args)));
    },
    allSettled(iterable) {
      const C = this;
      requireConstructor(C);
      return new C((resolve, reject) => {
        const promiseResolve = C.resolve;
        if (!isCallable(promiseResolve)) throw new TypeError('Promise resolve is not callable');
        const values = [];
        let remaining = 1;
        let index = 0;
        for (const item of iterable) {
          const position = index++;
          values.push(undefined);
          remaining++;
          let called = false;
          apply(promiseResolve, C, [item]).then(
            (value) => {
              if (called) return;
              called = true;
              values[position] = { status: 'fulfilled', value };
              if (--remaining === 0) resolve(values);
            },
            (reason) => {
              if (called) return;
              called = true;
              values[position] = { status: 'rejected', reason };
              if (--remaining === 0) resolve(values);
            },
          );
        }
        if (--remaining === 0) resolve(values);
      });
    },
    any(iterable) {
      const C = this;
      requireConstructor(C);
      return new C((resolve, reject) => {
        const promiseResolve = C.resolve;
        if (!isCallable(promiseResolve)) throw new TypeError('Promise resolve is not callable');
        const errors = [];
        let remaining = 1;
        let index = 0;
        for (const item of iterable) {
          const position = index++;
          errors.push(undefined);
          remaining++;
          let called = false;
          apply(promiseResolve, C, [item]).then(resolve, (reason) => {
            if (called) return;
            called = true;
            errors[position] = reason;
            if (--remaining === 0) reject(new AggregateError(errors, 'All promises were rejected'));
          });
        }
        if (--remaining === 0) reject(new AggregateError(errors, 'All promises were rejected'));
      });
    },
  });

  // ---- WeakRef / FinalizationRegistry ----------------------------------------
  function canBeHeldWeakly(value) {
    return isObject(value) || (typeof value === 'symbol' && Symbol.keyFor(value) === undefined);
  }
  const weakTargets = new WeakMap();
  function WeakRef(target) {
    if (new.target === undefined) throw new TypeError('WeakRef requires new');
    if (!canBeHeldWeakly(target)) throw new TypeError('invalid WeakRef target');
    const ref = Reflect.construct(Object, [], new.target);
    Object.setPrototypeOf(ref, new.target.prototype);
    weakTargets.set(ref, { target });
    return ref;
  }
  defineProperty(WeakRef, 'prototype', { value: {}, writable: false, enumerable: false, configurable: false });
  install(WeakRef.prototype, {
    constructor: WeakRef,
    deref() {
      const record = isObject(this) ? weakTargets.get(this) : undefined;
      if (record === undefined) throw new TypeError('not a WeakRef');
      return record.target;
    },
  });
  tag(WeakRef.prototype, 'WeakRef');
  defineGlobal('WeakRef', WeakRef);

  const registries = new WeakMap();
  function FinalizationRegistry(cleanup) {
    if (new.target === undefined) throw new TypeError('FinalizationRegistry requires new');
    if (!isCallable(cleanup)) throw new TypeError('cleanup callback must be callable');
    const registry = Reflect.construct(Object, [], new.target);
    Object.setPrototypeOf(registry, new.target.prototype);
    registries.set(registry, { cleanup, cells: [] });
    return registry;
  }
  defineProperty(FinalizationRegistry, 'prototype', { value: {}, writable: false, enumerable: false, configurable: false });
  function registryOf(value) {
    const record = isObject(value) ? registries.get(value) : undefined;
    if (record === undefined) throw new TypeError('not a FinalizationRegistry');
    return record;
  }
  install(FinalizationRegistry.prototype, {
    constructor: FinalizationRegistry,
    register(target, heldValue, unregisterToken) {
      const record = registryOf(this);
      if (!canBeHeldWeakly(target)) throw new TypeError('invalid registration target');
      if (target === heldValue) throw new TypeError('target and held value must differ');
      if (unregisterToken !== undefined && !canBeHeldWeakly(unregisterToken)) {
        throw new TypeError('invalid unregister token');
      }
      record.cells.push({ unregisterToken });
    },
    unregister(unregisterToken) {
      const record = registryOf(this);
      if (!canBeHeldWeakly(unregisterToken)) throw new TypeError('invalid unregister token');
      const before = record.cells.length;
      record.cells = record.cells.filter((cell) => cell.unregisterToken !== unregisterToken);
      return record.cells.length !== before;
    },
    cleanupSome(callback) {
      registryOf(this);
      if (callback !== undefined && !isCallable(callback)) throw new TypeError('callback must be callable');
    },
  });
  tag(FinalizationRegistry.prototype, 'FinalizationRegistry');
  defineGlobal('FinalizationRegistry', FinalizationRegistry);

  // ---- Error.isError / RegExp.escape --------------------------------------------
  install(Error, {
    isError(value) {
      return isObject(value) && Object.prototype.toString.call(value) === '[object Error]';
    },
  });
  const hex = (code, width) => code.toString(16).padStart(width, '0');
  install(RegExp, {
    escape(string) {
      if (typeof string !== 'string') throw new TypeError('RegExp.escape requires a string');
      let result = '';
      let first = true;
      for (const ch of string) {
        const code = ch.codePointAt(0);
        if (first && ((code >= 48 && code <= 57) || (code >= 65 && code <= 90) || (code >= 97 && code <= 122))) {
          result += '\\x' + hex(code, 2);
        } else if ('^$\\.*+?()[]{}|/'.includes(ch)) {
          result += '\\' + ch;
        } else if (',-=<>#&!%:;@~\'`"'.includes(ch)) {
          result += '\\x' + hex(code, 2);
        } else if (ch === '\t') result += '\\t';
        else if (ch === '\n') result += '\\n';
        else if (ch === '\v') result += '\\v';
        else if (ch === '\f') result += '\\f';
        else if (ch === '\r') result += '\\r';
        else if (
          code === 0x20 || code === 0xa0 || code === 0xfeff || code === 0x1680 ||
          (code >= 0x2000 && code <= 0x200a) || code === 0x2028 || code === 0x2029 ||
          code === 0x202f || code === 0x205f || code === 0x3000
        ) {
          result += code <= 0xff ? '\\x' + hex(code, 2) : '\\u' + hex(code, 4);
        } else if (code >= 0xd800 && code <= 0xdfff) {
          result += '\\u' + hex(code, 4);
        } else {
          result += ch;
        }
        first = false;
      }
      return result;
    },
  });
})();
