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
  // Error.stack is captured natively when an Error is constructed; these are the V8 knobs.
  const captureStack = __gustCaptureStack;
  defineProperty(Error, 'stackTraceLimit', {
    value: 10, writable: true, enumerable: true, configurable: true,
  });
  install(Error, {
    captureStackTrace(object, constructorOpt) {
      if (!isObject(object)) throw new TypeError('Invalid argument');
      captureStack(object, constructorOpt);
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
  // ---- ArrayBuffer, typed arrays and DataView -------------------------------
  // The element storage is native (`ObjectKind::TypedArray`); the generic methods are here.
  const typedConstructors = [
    Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array,
    Int32Array, Uint32Array, Float32Array, Float64Array, BigInt64Array, BigUint64Array,
  ];
  const nativeIsView = ArrayBuffer.isView;
  const isTypedArray = (value) => nativeIsView(value);
  function TypedArray() {
    throw new TypeError('Abstract class TypedArray not directly constructable');
  }
  const TypedArrayPrototype = Object.getPrototypeOf(Uint8Array.prototype);
  defineProperty(TypedArray, 'prototype', {
    value: TypedArrayPrototype, writable: false, enumerable: false, configurable: false,
  });
  install(TypedArrayPrototype, { constructor: TypedArray });
  const typedNames = [
    'Int8Array', 'Uint8Array', 'Uint8ClampedArray', 'Int16Array', 'Uint16Array',
    'Int32Array', 'Uint32Array', 'Float32Array', 'Float64Array', 'BigInt64Array',
    'BigUint64Array',
  ];
  typedConstructors.forEach((C, index) => {
    // Builtins resolve `name` through their prototype chain; pin it before re-parenting.
    defineProperty(C, 'name', {
      value: typedNames[index], writable: false, enumerable: false, configurable: true,
    });
    defineProperty(C, 'length', {
      value: 3, writable: false, enumerable: false, configurable: true,
    });
    Object.setPrototypeOf(C, TypedArray);
  });
  function validateTypedArray(value, method) {
    if (!isTypedArray(value)) throw new TypeError(method + ' called on incompatible receiver');
    return value;
  }
  function speciesConstructor(object, fallback) {
    const C = object.constructor;
    if (C === undefined) return fallback;
    if (!isObject(C)) throw new TypeError('constructor is not an object');
    const S = Symbol.species === undefined ? undefined : C[Symbol.species];
    if (S === undefined || S === null) return fallback;
    return S;
  }
  function typedCreate(exemplar, args) {
    const C = speciesConstructor(exemplar, Object.getPrototypeOf(exemplar).constructor);
    const created = new C(...args);
    validateTypedArray(created, 'TypedArray species');
    if (args.length === 1 && typeof args[0] === 'number' && created.length < args[0]) {
      throw new TypeError('species constructor returned a too small typed array');
    }
    return created;
  }
  function relativeIndex(value, length, fallback) {
    if (value === undefined) return fallback;
    const relative = toIntegerOrInfinity(value);
    if (relative < 0) return Math.max(length + relative, 0);
    return Math.min(relative, length);
  }
  const arrayPrototype = Array.prototype;
  const delegated = {};
  for (const name of [
    'forEach', 'indexOf', 'lastIndexOf', 'includes', 'find', 'findIndex', 'findLast',
    'findLastIndex', 'every', 'some', 'reduce', 'reduceRight', 'join', 'at', 'reverse',
    'keys', 'entries', 'values',
  ]) {
    const method = arrayPrototype[name];
    delegated[name] = {
      [name](...args) {
        validateTypedArray(this, name);
        return apply(method, this, args);
      },
    }[name];
  }
  install(TypedArrayPrototype, delegated);
  function numericCompare(a, b) {
    if (a !== a) return b !== b ? 0 : 1;
    if (b !== b) return -1;
    if (a < b) return -1;
    if (a > b) return 1;
    if (a === 0 && b === 0) {
      const negativeA = Object.is(a, -0);
      const negativeB = Object.is(b, -0);
      return negativeA === negativeB ? 0 : negativeA ? -1 : 1;
    }
    return 0;
  }
  install(TypedArrayPrototype, {
    [Symbol.iterator]: TypedArrayPrototype.values,
    toLocaleString() {
      validateTypedArray(this, 'toLocaleString');
      return apply(arrayPrototype.toLocaleString || arrayPrototype.join, this, []);
    },
    fill(value, start, end) {
      validateTypedArray(this, 'fill');
      const length = this.length;
      const number = typeof value === 'bigint' ? value : +value;
      const from = relativeIndex(start, length, 0);
      const to = relativeIndex(end, length, length);
      for (let k = from; k < to; k++) this[k] = number;
      return this;
    },
    set(source, offset) {
      validateTypedArray(this, 'set');
      const target = toIntegerOrInfinity(offset);
      if (target < 0) throw new RangeError('offset is out of bounds');
      const src = isTypedArray(source) ? source : toObject(source);
      const length = toLength(src.length);
      if (length + target > this.length) throw new RangeError('offset is out of bounds');
      if (isTypedArray(src) && src.buffer === this.buffer) {
        const copy = new Array(length);
        for (let k = 0; k < length; k++) copy[k] = src[k];
        for (let k = 0; k < length; k++) this[target + k] = copy[k];
      } else {
        for (let k = 0; k < length; k++) this[target + k] = src[k];
      }
    },
    subarray(begin, end) {
      validateTypedArray(this, 'subarray');
      const length = this.length;
      const from = relativeIndex(begin, length, 0);
      const to = relativeIndex(end, length, length);
      const count = Math.max(to - from, 0);
      return typedCreate(this, [this.buffer, this.byteOffset + from * this.BYTES_PER_ELEMENT, count]);
    },
    slice(start, end) {
      validateTypedArray(this, 'slice');
      const length = this.length;
      const from = relativeIndex(start, length, 0);
      const to = relativeIndex(end, length, length);
      const count = Math.max(to - from, 0);
      const result = typedCreate(this, [count]);
      for (let k = 0; k < count; k++) result[k] = this[from + k];
      return result;
    },
    map(callback, thisArg) {
      validateTypedArray(this, 'map');
      if (!isCallable(callback)) throw new TypeError('callback is not a function');
      const length = this.length;
      const result = typedCreate(this, [length]);
      for (let k = 0; k < length; k++) result[k] = apply(callback, thisArg, [this[k], k, this]);
      return result;
    },
    filter(callback, thisArg) {
      validateTypedArray(this, 'filter');
      if (!isCallable(callback)) throw new TypeError('callback is not a function');
      const length = this.length;
      const kept = [];
      for (let k = 0; k < length; k++) {
        const value = this[k];
        if (apply(callback, thisArg, [value, k, this])) kept.push(value);
      }
      const result = typedCreate(this, [kept.length]);
      for (let k = 0; k < kept.length; k++) result[k] = kept[k];
      return result;
    },
    copyWithin(target, start, end) {
      validateTypedArray(this, 'copyWithin');
      const length = this.length;
      const to = relativeIndex(target, length, 0);
      const from = relativeIndex(start, length, 0);
      const final = relativeIndex(end, length, length);
      const count = Math.min(final - from, length - to);
      if (count > 0) {
        const copy = new Array(count);
        for (let k = 0; k < count; k++) copy[k] = this[from + k];
        for (let k = 0; k < count; k++) this[to + k] = copy[k];
      }
      return this;
    },
    sort(comparefn) {
      if (comparefn !== undefined && !isCallable(comparefn)) {
        throw new TypeError('comparator must be a function');
      }
      validateTypedArray(this, 'sort');
      const length = this.length;
      const values = new Array(length);
      for (let k = 0; k < length; k++) values[k] = this[k];
      values.sort(comparefn === undefined ? numericCompare : comparefn);
      for (let k = 0; k < length; k++) this[k] = values[k];
      return this;
    },
    toReversed() {
      validateTypedArray(this, 'toReversed');
      const length = this.length;
      const result = new (Object.getPrototypeOf(this).constructor)(length);
      for (let k = 0; k < length; k++) result[k] = this[length - k - 1];
      return result;
    },
    toSorted(comparefn) {
      if (comparefn !== undefined && !isCallable(comparefn)) {
        throw new TypeError('comparator must be a function');
      }
      validateTypedArray(this, 'toSorted');
      const result = new (Object.getPrototypeOf(this).constructor)(this.length);
      for (let k = 0; k < result.length; k++) result[k] = this[k];
      return result.sort(comparefn);
    },
    with(index, value) {
      validateTypedArray(this, 'with');
      const length = this.length;
      const relative = toIntegerOrInfinity(index);
      const actual = relative >= 0 ? relative : length + relative;
      const number = +value;
      if (actual < 0 || actual >= length) throw new RangeError('invalid index');
      const result = new (Object.getPrototypeOf(this).constructor)(length);
      for (let k = 0; k < length; k++) result[k] = k === actual ? number : this[k];
      return result;
    },
  });
  defineProperty(TypedArrayPrototype, 'toString', {
    value: arrayPrototype.toString, writable: true, enumerable: false, configurable: true,
  });
  defineProperty(TypedArrayPrototype, Symbol.toStringTag, {
    get() {
      if (!isTypedArray(this)) return undefined;
      for (const C of typedConstructors) if (this instanceof C) return C.name;
      return undefined;
    },
    enumerable: false,
    configurable: true,
  });
  install(TypedArray, {
    from(source, mapFn, thisArg) {
      if (typeof this !== 'function') throw new TypeError('TypedArray.from requires a constructor');
      if (mapFn !== undefined && !isCallable(mapFn)) throw new TypeError('mapFn is not a function');
      const values = Array.from(source);
      const result = new this(values.length);
      for (let k = 0; k < values.length; k++) {
        result[k] = mapFn === undefined ? values[k] : apply(mapFn, thisArg, [values[k], k]);
      }
      return result;
    },
    of(...items) {
      if (typeof this !== 'function') throw new TypeError('TypedArray.of requires a constructor');
      const result = new this(items.length);
      for (let k = 0; k < items.length; k++) result[k] = items[k];
      return result;
    },
  });
  if (Symbol.species !== undefined) {
    defineProperty(TypedArray, Symbol.species, {
      get() { return this; }, enumerable: false, configurable: true,
    });
  }

  // ArrayBuffer.prototype.slice and the view test that also recognises DataView.
  const dataViewSlots = new WeakMap();
  install(ArrayBuffer.prototype, {
    slice(begin, end) {
      if (!(isObject(this) && this.byteLength !== undefined && !isTypedArray(this))) {
        throw new TypeError('ArrayBuffer.prototype.slice called on incompatible receiver');
      }
      const length = this.byteLength;
      const from = relativeIndex(begin, length, 0);
      const to = relativeIndex(end, length, length);
      const count = Math.max(to - from, 0);
      const C = speciesConstructor(this, ArrayBuffer);
      const result = new C(count);
      if (!isObject(result) || result.byteLength === undefined || isTypedArray(result)) {
        throw new TypeError('species constructor did not return an ArrayBuffer');
      }
      if (result === this) throw new TypeError('species constructor returned the same ArrayBuffer');
      if (result.byteLength < count) throw new TypeError('species constructor returned a too small ArrayBuffer');
      new Uint8Array(result).set(new Uint8Array(this, from, count));
      return result;
    },
  });
  tag(ArrayBuffer.prototype, 'ArrayBuffer');
  install(ArrayBuffer, {
    isView(value) {
      return isTypedArray(value) || (isObject(value) && dataViewSlots.has(value));
    },
  });

  // DataView: bounds-checked, endian-aware access to a buffer, built on a scratch buffer.
  const bigIntAsIntN = BigInt.asIntN;
  const scratch = new ArrayBuffer(8);
  const scratchBytes = new Uint8Array(scratch);
  const scratchViews = {
    Int8: new Int8Array(scratch, 0, 1), Uint8: new Uint8Array(scratch, 0, 1),
    Int16: new Int16Array(scratch, 0, 1), Uint16: new Uint16Array(scratch, 0, 1),
    Int32: new Int32Array(scratch, 0, 1), Uint32: new Uint32Array(scratch, 0, 1),
    Float32: new Float32Array(scratch, 0, 1), Float64: new Float64Array(scratch, 0, 1),
    BigInt64: new BigInt64Array(scratch, 0, 1), BigUint64: new BigUint64Array(scratch, 0, 1),
  };
  function toIndex(value) {
    const integer = toIntegerOrInfinity(value);
    if (integer < 0 || integer > MAX_SAFE) throw new RangeError('invalid index');
    return integer;
  }
  function slotsOf(view) {
    const slots = isObject(view) ? dataViewSlots.get(view) : undefined;
    if (slots === undefined) throw new TypeError('receiver is not a DataView');
    return slots;
  }
  class DataView {
    constructor(buffer, byteOffset, byteLength) {
      if (new.target === undefined) throw new TypeError("Constructor DataView requires 'new'");
      if (!isObject(buffer) || isTypedArray(buffer) || typeof buffer.byteLength !== 'number') {
        throw new TypeError('First argument to DataView constructor must be an ArrayBuffer');
      }
      const offset = toIndex(byteOffset);
      const size = buffer.byteLength;
      if (offset > size) throw new RangeError('Start offset is outside the bounds of the buffer');
      const length = byteLength === undefined ? size - offset : toIndex(byteLength);
      if (offset + length > size) throw new RangeError('Invalid DataView length');
      dataViewSlots.set(this, {
        buffer, offset, length, bytes: new Uint8Array(buffer, offset, length),
      });
    }
    get buffer() { return slotsOf(this).buffer; }
    get byteLength() { return slotsOf(this).length; }
    get byteOffset() { return slotsOf(this).offset; }
  }
  tag(DataView.prototype, 'DataView');
  const dataViewMethods = {};
  for (const [type, size] of [
    ['Int8', 1], ['Uint8', 1], ['Int16', 2], ['Uint16', 2],
    ['Int32', 4], ['Uint32', 4], ['Float32', 4], ['Float64', 8], ['BigInt64', 8],
    ['BigUint64', 8],
  ]) {
    const view = scratchViews[type];
    dataViewMethods['get' + type] = {
      ['get' + type](byteOffset, littleEndian) {
        const slots = slotsOf(this);
        const index = toIndex(byteOffset);
        if (index + size > slots.length) throw new RangeError('Offset is outside the bounds of the DataView');
        const bytes = slots.bytes;
        if (littleEndian) for (let i = 0; i < size; i++) scratchBytes[i] = bytes[index + i];
        else for (let i = 0; i < size; i++) scratchBytes[i] = bytes[index + size - 1 - i];
        return view[0];
      },
    }['get' + type];
    dataViewMethods['set' + type] = {
      ['set' + type](byteOffset, value, littleEndian) {
        const slots = slotsOf(this);
        const index = toIndex(byteOffset);
        const number = type.startsWith('Big') ? bigIntAsIntN(64, value) : +value;
        if (index + size > slots.length) throw new RangeError('Offset is outside the bounds of the DataView');
        view[0] = number;
        const bytes = slots.bytes;
        if (littleEndian) for (let i = 0; i < size; i++) bytes[index + i] = scratchBytes[i];
        else for (let i = 0; i < size; i++) bytes[index + size - 1 - i] = scratchBytes[i];
      },
    }['set' + type];
  }
  install(DataView.prototype, dataViewMethods);
  defineGlobal('DataView', DataView);

  // ---- TextEncoder / TextDecoder (UTF-8 and UTF-16LE) -------------------------
  // Hosts that provide their own versions simply define the globals first.
  const utf8Encode = __gustUtf8Encode;
  const utf8Decode = __gustUtf8Decode;
  const encodingNames = {
    'utf-8': 'utf-8', utf8: 'utf-8', 'unicode-1-1-utf-8': 'utf-8',
    'utf-16le': 'utf-16le', 'utf-16': 'utf-16le', 'ucs-2': 'utf-16le',
    'unicode-1-1-utf-16': 'utf-16le',
  };
  const textState = new WeakMap();
  function sourceBytes(input) {
    if (input === undefined) return new Uint8Array(0);
    if (isTypedArray(input)) {
      return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
    }
    if (isObject(input) && dataViewSlots.has(input)) {
      return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
    }
    if (isObject(input) && typeof input.byteLength === 'number' && input.constructor === ArrayBuffer) {
      return new Uint8Array(input);
    }
    throw new TypeError("The provided value is not of type '(ArrayBuffer or ArrayBufferView)'");
  }
  function utf8Length(codePoint) {
    return codePoint < 0x80 ? 1 : codePoint < 0x800 ? 2 : codePoint < 0x10000 ? 3 : 4;
  }
  class TextEncoder {
    constructor() {
      textState.set(this, 'encoder');
    }
    get encoding() {
      if (textState.get(this) !== 'encoder') throw new TypeError('receiver is not a TextEncoder');
      return 'utf-8';
    }
    encode(input) {
      if (textState.get(this) !== 'encoder') throw new TypeError('receiver is not a TextEncoder');
      return new Uint8Array(utf8Encode(input === undefined ? '' : String(input)));
    }
    encodeInto(source, destination) {
      if (textState.get(this) !== 'encoder') throw new TypeError('receiver is not a TextEncoder');
      source = String(source);
      if (!(destination instanceof Uint8Array)) {
        throw new TypeError("The provided value is not of type 'Uint8Array'");
      }
      const bytes = new Uint8Array(utf8Encode(source));
      if (bytes.length <= destination.length) {
        destination.set(bytes);
        return { read: source.length, written: bytes.length };
      }
      let read = 0;
      let written = 0;
      for (const character of source) {
        const length = utf8Length(character.codePointAt(0));
        if (written + length > destination.length) break;
        read += character.length;
        written += length;
      }
      destination.set(new Uint8Array(bytes.buffer, 0, written));
      return { read, written };
    }
  }
  tag(TextEncoder.prototype, 'TextEncoder');
  // The length of the incomplete UTF-8 sequence at the end of `bytes`, if any.
  function incompleteTail(bytes) {
    const limit = Math.min(3, bytes.length);
    for (let back = 1; back <= limit; back++) {
      const byte = bytes[bytes.length - back];
      if ((byte & 0xC0) === 0x80) continue;
      const needed = byte >= 0xF0 && byte <= 0xF4 ? 4 : byte >= 0xE0 ? 3 : byte >= 0xC2 && byte < 0xE0 ? 2 : 1;
      return needed > back ? back : 0;
    }
    return 0;
  }
  class TextDecoder {
    constructor(label, options) {
      const name = encodingNames[(label === undefined ? 'utf-8' : String(label)).trim().toLowerCase()];
      if (name === undefined) throw new RangeError("The encoding label provided ('" + label + "') is invalid.");
      if (options !== undefined && options !== null && !isObject(options)) {
        throw new TypeError('options must be an object');
      }
      textState.set(this, {
        encoding: name,
        fatal: options !== undefined && options !== null && !!options.fatal,
        ignoreBOM: options !== undefined && options !== null && !!options.ignoreBOM,
        pending: new Uint8Array(0),
        seenBOM: false,
      });
    }
    get encoding() { return stateOf(this).encoding; }
    get fatal() { return stateOf(this).fatal; }
    get ignoreBOM() { return stateOf(this).ignoreBOM; }
    decode(input, options) {
      const state = stateOf(this);
      const stream = options !== undefined && options !== null && !!options.stream;
      let bytes = sourceBytes(input);
      if (state.pending.length > 0) {
        const joined = new Uint8Array(state.pending.length + bytes.length);
        joined.set(state.pending);
        joined.set(bytes, state.pending.length);
        bytes = joined;
        state.pending = new Uint8Array(0);
      }
      if (state.encoding === 'utf-16le') return decodeUtf16(state, bytes, stream);
      if (stream) {
        const tail = incompleteTail(bytes);
        if (tail > 0) {
          state.pending = bytes.slice(bytes.length - tail);
          bytes = bytes.subarray(0, bytes.length - tail);
        }
      }
      // The byte-order mark is dropped only at the very start of a stream.
      const text = utf8Decode(bytes, state.fatal, state.ignoreBOM || state.seenBOM);
      if (stream) state.seenBOM = state.seenBOM || bytes.length > 0;
      else state.seenBOM = false;
      return text;
    }
  }
  function stateOf(decoder) {
    const state = isObject(decoder) ? textState.get(decoder) : undefined;
    if (state === undefined || state === 'encoder') throw new TypeError('receiver is not a TextDecoder');
    return state;
  }
  function decodeUtf16(state, bytes, stream) {
    let length = bytes.length - (bytes.length % 2);
    if (stream && length >= 2) {
      const last = bytes[length - 1] << 8 | bytes[length - 2];
      if (last >= 0xD800 && last <= 0xDBFF) length -= 2;
    }
    if (stream) {
      if (length < bytes.length) state.pending = bytes.slice(length);
    } else if (length < bytes.length && state.fatal) {
      throw new TypeError('The encoded data was not valid for encoding utf-16le');
    }
    let result = '';
    let index = 0;
    if (!state.ignoreBOM && !state.seenBOM && length >= 2 && bytes[0] === 0xFF && bytes[1] === 0xFE) index = 2;
    for (; index < length; index += 2) {
      const unit = bytes[index] | bytes[index + 1] << 8;
      if (unit >= 0xD800 && unit <= 0xDBFF && index + 3 < length) {
        const next = bytes[index + 2] | bytes[index + 3] << 8;
        if (next >= 0xDC00 && next <= 0xDFFF) {
          result += String.fromCharCode(unit, next);
          index += 2;
          continue;
        }
      }
      if (unit >= 0xD800 && unit <= 0xDFFF) {
        if (state.fatal) throw new TypeError('The encoded data was not valid for encoding utf-16le');
        result += '\uFFFD';
        continue;
      }
      result += String.fromCharCode(unit);
    }
    if (!stream && length < bytes.length) result += '\uFFFD';
    state.seenBOM = stream && (state.seenBOM || length > 0);
    return result;
  }
  tag(TextDecoder.prototype, 'TextDecoder');
  defineGlobal('TextEncoder', TextEncoder);
  defineGlobal('TextDecoder', TextDecoder);

  // ---- GeneratorFunction, AsyncFunction, AsyncGeneratorFunction ---------------------
  // Like `Function`, these build a function from text; the engine does the work.
  const dynamicFunction = __gustDynamicFunction;
  for (const [name, prefix, sample] of [
    ['GeneratorFunction', 'function*', function* () {}],
    ['AsyncFunction', 'async function', async function () {}],
    ['AsyncGeneratorFunction', 'async function*', async function* () {}],
  ]) {
    const home = Object.getPrototypeOf(sample);
    const Constructor = {
      [name]: function (...args) {
        return dynamicFunction(prefix, args);
      },
    }[name];
    defineProperty(Constructor, 'length', { value: 1, configurable: true });
    defineProperty(Constructor, 'prototype', {
      value: home, writable: false, enumerable: false, configurable: false,
    });
    Object.setPrototypeOf(Constructor, Function);
    defineProperty(home, 'constructor', {
      value: Constructor, writable: false, enumerable: false, configurable: true,
    });
  }

  // ---- Symbol.species ---------------------------------------------------------
  // `get [Symbol.species]() { return this; }` on the constructors that create derived
  // objects (Array methods, Promise.prototype.then, ArrayBuffer.prototype.slice, ...).
  for (const C of [Array, Promise, RegExp, Map, Set, ArrayBuffer, TypedArray]) {
    const get = getOwnPropertyDescriptor(
      { get [Symbol.species]() { return this; } },
      Symbol.species,
    ).get;
    defineProperty(C, Symbol.species, { get, enumerable: false, configurable: true });
  }
})();
