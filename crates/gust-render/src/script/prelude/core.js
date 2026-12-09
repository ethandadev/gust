// Gust page library, part 1: helpers, DOMException, events, timers.
//
// Everything here runs once per document, before the first page script, inside one strict
// function. `global` is `window`; `N` is the host bridge (see native.rs). Names the page may
// see are published at the end of each part with `publish`.

const hostSetTimeout = setTimeout;
const hostClearTimeout = clearTimeout;
const hostQueueMicrotask = queueMicrotask;

// Own data properties on `window` act as globals; `publish` also makes them non-enumerable
// in spirit by keeping them out of any object the page iterates.
function publish(name, value) {
  global[name] = value;
}
function publishAll(table) {
  for (const key of Object.keys(table)) publish(key, table[key]);
}
function define(target, table) {
  for (const key of Object.keys(table)) {
    Object.defineProperty(target, key, {
      value: table[key],
      writable: true,
      configurable: true,
      enumerable: false,
    });
  }
}
function defineGetters(target, table) {
  for (const key of Object.keys(table)) {
    Object.defineProperty(target, key, {
      get: table[key],
      configurable: true,
      enumerable: true,
    });
  }
}
function isObjectLike(value) {
  return (typeof value === 'object' && value !== null) || typeof value === 'function';
}
function isCallable(value) {
  return typeof value === 'function';
}
function callFunction(fn, thisArg, args) {
  return typeof fn.apply === 'function' ? fn.apply(thisArg, args) : fn(...args);
}
function reportError(error) {
  let text;
  try {
    text = error && error.stack ? String(error.stack) : String(error);
  } catch (_) {
    text = 'unprintable error';
  }
  N.reportError(text);
}
function toNumber(value, fallback) {
  const number = Number(value);
  return number === number ? number : fallback;
}

// ---------------------------------------------------------------------------------------
// DOMException

const DOM_EXCEPTION_CODES = {
  IndexSizeError: 1,
  HierarchyRequestError: 3,
  WrongDocumentError: 4,
  InvalidCharacterError: 5,
  NoModificationAllowedError: 7,
  NotFoundError: 8,
  NotSupportedError: 9,
  InUseAttributeError: 10,
  InvalidStateError: 11,
  SyntaxError: 12,
  InvalidModificationError: 13,
  NamespaceError: 14,
  InvalidAccessError: 15,
  TypeMismatchError: 17,
  SecurityError: 18,
  NetworkError: 19,
  AbortError: 20,
  URLMismatchError: 21,
  QuotaExceededError: 22,
  TimeoutError: 23,
  InvalidNodeTypeError: 24,
  DataCloneError: 25,
};

class DOMException extends Error {
  constructor(message = '', name = 'Error') {
    super(String(message));
    Object.defineProperty(this, 'name', { value: String(name), configurable: true, writable: true });
    Object.defineProperty(this, 'code', {
      value: DOM_EXCEPTION_CODES[name] || 0,
      configurable: true,
      writable: true,
    });
  }
}
for (const key of Object.keys(DOM_EXCEPTION_CODES)) {
  const constant = key
    .replace(/Error$/, '')
    .replace(/([a-z])([A-Z])/g, '$1_$2')
    .toUpperCase() + '_ERR';
  Object.defineProperty(DOMException, constant, { value: DOM_EXCEPTION_CODES[key] });
  Object.defineProperty(DOMException.prototype, constant, { value: DOM_EXCEPTION_CODES[key] });
}

// ---------------------------------------------------------------------------------------
// Events

const STATE = Symbol('eventState');
const LISTENERS = Symbol('listeners');
const hostListeners = new Map();

class Event {
  constructor(type, init) {
    if (arguments.length === 0) {
      throw new TypeError("Failed to construct 'Event': 1 argument required, but only 0 present.");
    }
    if (init !== undefined && init !== null && !isObjectLike(init)) {
      throw new TypeError("Failed to construct 'Event': parameter 2 is not of type 'EventInit'.");
    }
    init = init || {};
    this.type = String(type);
    this.target = null;
    this.srcElement = null;
    this.currentTarget = null;
    this.eventPhase = 0;
    this.bubbles = !!init.bubbles;
    this.cancelable = !!init.cancelable;
    this.composed = !!init.composed;
    this.defaultPrevented = false;
    this.isTrusted = false;
    this.timeStamp = N.now();
    Object.defineProperty(this, STATE, {
      value: { stop: false, immediate: false, passive: false, dispatching: false, path: [] },
    });
  }
  get cancelBubble() {
    return this[STATE].stop;
  }
  set cancelBubble(value) {
    if (value) this[STATE].stop = true;
  }
  get returnValue() {
    return !this.defaultPrevented;
  }
  set returnValue(value) {
    if (!value) this.preventDefault();
  }
  preventDefault() {
    if (this.cancelable && !this[STATE].passive) this.defaultPrevented = true;
  }
  stopPropagation() {
    this[STATE].stop = true;
  }
  stopImmediatePropagation() {
    this[STATE].stop = true;
    this[STATE].immediate = true;
  }
  composedPath() {
    return this[STATE].dispatching ? this[STATE].path.slice() : [];
  }
  initEvent(type, bubbles, cancelable) {
    if (this[STATE].dispatching) return;
    this.type = String(type);
    this.bubbles = !!bubbles;
    this.cancelable = !!cancelable;
    this.defaultPrevented = false;
    this[STATE].stop = false;
    this[STATE].immediate = false;
  }
}
for (const [name, value] of [['NONE', 0], ['CAPTURING_PHASE', 1], ['AT_TARGET', 2], ['BUBBLING_PHASE', 3]]) {
  Object.defineProperty(Event, name, { value });
  Object.defineProperty(Event.prototype, name, { value });
}

// Event subclasses are declared as data: parent, then the init members with their defaults.
const EVENT_CLASSES = {};
function eventClass(name, Parent, fields, after) {
  const holder = {
    [name]: class extends Parent {
      constructor(type, init) {
        super(type, init);
        const source = init || {};
        for (const key of Object.keys(fields)) {
          this[key] = key in source && source[key] !== undefined ? source[key] : fields[key];
        }
        if (after) after(this, source);
      }
    },
  };
  EVENT_CLASSES[name] = holder[name];
  return holder[name];
}

const modifierFields = {
  ctrlKey: false,
  shiftKey: false,
  altKey: false,
  metaKey: false,
};
function modifierState(event, key) {
  switch (key) {
    case 'Control': return !!event.ctrlKey;
    case 'Shift': return !!event.shiftKey;
    case 'Alt': return !!event.altKey;
    case 'Meta': return !!event.metaKey;
    default: return false;
  }
}

const UIEvent = eventClass('UIEvent', Event, { view: null, detail: 0 });
const MouseEvent = eventClass(
  'MouseEvent',
  UIEvent,
  {
    ...modifierFields,
    screenX: 0,
    screenY: 0,
    clientX: 0,
    clientY: 0,
    button: 0,
    buttons: 0,
    relatedTarget: null,
  },
  (event) => {
    event.pageX = event.clientX;
    event.pageY = event.clientY;
    event.offsetX = event.clientX;
    event.offsetY = event.clientY;
    event.x = event.clientX;
    event.y = event.clientY;
    event.movementX = 0;
    event.movementY = 0;
  },
);
MouseEvent.prototype.getModifierState = function (key) {
  return modifierState(this, key);
};
const PointerEvent = eventClass('PointerEvent', MouseEvent, {
  pointerId: 0,
  width: 1,
  height: 1,
  pressure: 0,
  tangentialPressure: 0,
  tiltX: 0,
  tiltY: 0,
  twist: 0,
  pointerType: '',
  isPrimary: false,
});
const WheelEvent = eventClass('WheelEvent', MouseEvent, {
  deltaX: 0,
  deltaY: 0,
  deltaZ: 0,
  deltaMode: 0,
});
const KeyboardEvent = eventClass('KeyboardEvent', UIEvent, {
  ...modifierFields,
  key: '',
  code: '',
  location: 0,
  repeat: false,
  isComposing: false,
  keyCode: 0,
  charCode: 0,
});
KeyboardEvent.prototype.getModifierState = function (key) {
  return modifierState(this, key);
};
const TouchEvent = eventClass('TouchEvent', UIEvent, {
  ...modifierFields,
  touches: [],
  targetTouches: [],
  changedTouches: [],
});
const FocusEvent = eventClass('FocusEvent', UIEvent, { relatedTarget: null });
const InputEvent = eventClass('InputEvent', UIEvent, { data: null, isComposing: false, inputType: '' });
const CompositionEvent = eventClass('CompositionEvent', UIEvent, { data: '' });
const CustomEvent = eventClass('CustomEvent', Event, { detail: null });
CustomEvent.prototype.initCustomEvent = function (type, bubbles, cancelable, detail) {
  this.initEvent(type, bubbles, cancelable);
  this.detail = detail === undefined ? null : detail;
};
const MessageEvent = eventClass('MessageEvent', Event, {
  data: null,
  origin: '',
  lastEventId: '',
  source: null,
  ports: [],
});
const ErrorEvent = eventClass('ErrorEvent', Event, {
  message: '',
  filename: '',
  lineno: 0,
  colno: 0,
  error: null,
});
const PromiseRejectionEvent = eventClass('PromiseRejectionEvent', Event, {
  promise: null,
  reason: undefined,
});
const ProgressEvent = eventClass('ProgressEvent', Event, {
  lengthComputable: false,
  loaded: 0,
  total: 0,
});
const StorageEvent = eventClass('StorageEvent', Event, {
  key: null,
  oldValue: null,
  newValue: null,
  url: '',
  storageArea: null,
});
const PopStateEvent = eventClass('PopStateEvent', Event, { state: null });
const HashChangeEvent = eventClass('HashChangeEvent', Event, { oldURL: '', newURL: '' });
const PageTransitionEvent = eventClass('PageTransitionEvent', Event, { persisted: false });
const CloseEvent = eventClass('CloseEvent', Event, { wasClean: false, code: 0, reason: '' });
const AnimationEvent = eventClass('AnimationEvent', Event, {
  animationName: '',
  elapsedTime: 0,
  pseudoElement: '',
});
const TransitionEvent = eventClass('TransitionEvent', Event, {
  propertyName: '',
  elapsedTime: 0,
  pseudoElement: '',
});
const ClipboardEvent = eventClass('ClipboardEvent', Event, { clipboardData: null });
const DragEvent = eventClass('DragEvent', MouseEvent, { dataTransfer: null });
const MediaQueryListEvent = eventClass('MediaQueryListEvent', Event, { media: '', matches: false });
const SubmitEvent = eventClass('SubmitEvent', Event, { submitter: null });
const SecurityPolicyViolationEvent = eventClass('SecurityPolicyViolationEvent', Event, {
  blockedURI: '',
  violatedDirective: '',
  effectiveDirective: '',
  originalPolicy: '',
  disposition: 'enforce',
  statusCode: 0,
});

const EVENT_INTERFACES = {
  event: Event,
  events: Event,
  htmlevents: Event,
  uievent: UIEvent,
  uievents: UIEvent,
  mouseevent: MouseEvent,
  mouseevents: MouseEvent,
  keyboardevent: KeyboardEvent,
  customevent: CustomEvent,
  messageevent: MessageEvent,
  focusevent: FocusEvent,
  touchevent: TouchEvent,
  hashchangeevent: HashChangeEvent,
  storageevent: StorageEvent,
};

// ---------------------------------------------------------------------------------------
// EventTarget and dispatch

function listenerTable(target, create) {
  if (target instanceof EventTarget) {
    let table = target[LISTENERS];
    if (!table && create) {
      table = new Map();
      Object.defineProperty(target, LISTENERS, { value: table });
    }
    return table;
  }
  let table = hostListeners.get(target);
  if (!table && create) {
    table = new Map();
    hostListeners.set(target, table);
  }
  return table;
}

function parseListenerOptions(options) {
  const result = { capture: false, once: false, passive: undefined, signal: undefined };
  if (typeof options === 'boolean') {
    result.capture = options;
  } else if (isObjectLike(options)) {
    result.capture = !!options.capture;
    result.once = !!options.once;
    if (options.passive !== undefined) result.passive = !!options.passive;
    result.signal = options.signal;
  }
  return result;
}

class EventTarget {
  constructor() {}
  addEventListener(type, callback, options) {
    if (callback === null || callback === undefined) return;
    if (!isObjectLike(callback)) {
      throw new TypeError(
        "Failed to execute 'addEventListener' on 'EventTarget': parameter 2 is not of type 'Object'.",
      );
    }
    const settings = parseListenerOptions(options);
    if (settings.signal && settings.signal.aborted) return;
    type = String(type);
    const table = listenerTable(this, true);
    let list = table.get(type);
    if (!list) {
      list = [];
      table.set(type, list);
    }
    for (const item of list) {
      if (item.callback === callback && item.capture === settings.capture) return;
    }
    const record = {
      callback,
      capture: settings.capture,
      once: settings.once,
      passive: settings.passive,
      removed: false,
    };
    list.push(record);
    N.noteListener(type);
    if (settings.signal) {
      const target = this;
      settings.signal.addEventListener('abort', () => {
        target.removeEventListener(type, callback, { capture: settings.capture });
      });
    }
  }
  removeEventListener(type, callback, options) {
    const table = listenerTable(this, false);
    const list = table && table.get(String(type));
    if (!list) return;
    const capture = parseListenerOptions(options).capture;
    for (let i = 0; i < list.length; i++) {
      if (list[i].callback === callback && list[i].capture === capture) {
        list[i].removed = true;
        list.splice(i, 1);
        return;
      }
    }
  }
  dispatchEvent(event) {
    if (!(event instanceof Event)) {
      throw new TypeError("Failed to execute 'dispatchEvent' on 'EventTarget': parameter 1 is not of type 'Event'.");
    }
    if (event[STATE].dispatching) {
      throw new DOMException('The event is already being dispatched.', 'InvalidStateError');
    }
    return dispatchEvent(this, event);
  }
}

function eventPath(target) {
  const path = [target];
  if (typeof target.nodeType === 'number') {
    let node = target;
    while ((node = node.parentNode)) path.push(node);
    const root = path[path.length - 1];
    if (root.nodeType === 9) path.push(global);
  }
  return path;
}

function invokeListeners(target, event, capturing) {
  const table = listenerTable(target, false);
  const list = table && table.get(event.type);
  const state = event[STATE];
  if (list && list.length) {
    for (const record of list.slice()) {
      if (record.removed) continue;
      if (record.capture !== capturing) continue;
      if (record.once) {
        const index = list.indexOf(record);
        if (index >= 0) list.splice(index, 1);
        record.removed = true;
      }
      state.passive = record.passive === undefined ? false : record.passive;
      try {
        const callback = record.callback;
        if (typeof callback === 'function') {
          callback.call(target, event);
        } else if (callback && typeof callback.handleEvent === 'function') {
          callback.handleEvent(event);
        }
      } catch (error) {
        reportError(error);
      }
      state.passive = false;
      if (state.immediate) return;
    }
  }
  if (!capturing) {
    const handler = target['on' + event.type];
    if (typeof handler === 'function' && !state.immediate) {
      try {
        const result = handler.call(target, event);
        if (event.type === 'error' && target === global) {
          if (result === true) event.preventDefault();
        } else if (result === false) {
          event.preventDefault();
        }
      } catch (error) {
        reportError(error);
      }
    }
  }
}

function dispatchEvent(target, event) {
  const state = event[STATE];
  const path = eventPath(target);
  state.dispatching = true;
  state.path = path;
  state.stop = false;
  state.immediate = false;
  event.target = target;
  event.srcElement = target;
  for (let i = path.length - 1; i >= 0 && !state.stop; i--) {
    event.currentTarget = path[i];
    event.eventPhase = i === 0 ? 2 : 1;
    invokeListeners(path[i], event, true);
  }
  for (let i = 0; i < path.length && !state.stop; i++) {
    if (i > 0 && !event.bubbles) break;
    event.currentTarget = path[i];
    event.eventPhase = i === 0 ? 2 : 3;
    invokeListeners(path[i], event, false);
  }
  state.dispatching = false;
  state.path = [];
  state.stop = false;
  state.immediate = false;
  event.eventPhase = 0;
  event.currentTarget = null;
  return !event.defaultPrevented;
}

// Events the browser itself raises: clicks, media events, lifecycle events. Rust calls this.
N.entry('dispatch', function (target, type, trusted) {
  let event;
  if (type === 'click') {
    event = new MouseEvent('click', {
      bubbles: true,
      cancelable: true,
      composed: true,
      view: global,
      detail: 1,
    });
  } else {
    event = new Event(type, { bubbles: type === 'DOMContentLoaded' || type === 'readystatechange' });
  }
  event.isTrusted = !!trusted;
  return dispatchEvent(target, event) ? false : true;
});

// ---------------------------------------------------------------------------------------
// Host prototypes. `Element.prototype.foo = fn` registers `fn` as a method of every element;
// the Proxy's set trap forwards functions to the host method table.

const PROTOTYPE_PARENT = {
  Element: 'Node',
  HTMLElement: 'Element',
  Document: 'Node',
  Text: 'Node',
  DocumentFragment: 'Node',
  ShadowRoot: 'DocumentFragment',
  CharacterData: 'Node',
  Comment: 'CharacterData',
  Attr: 'Node',
  SVGElement: 'Element',
  SVGGraphicsElement: 'SVGElement',
  SVGSVGElement: 'SVGGraphicsElement',
  HTMLMediaElement: 'HTMLElement',
  HTMLVideoElement: 'HTMLMediaElement',
  HTMLAudioElement: 'HTMLMediaElement',
};
const hostPrototypes = {};
function hostPrototype(name) {
  if (hostPrototypes[name]) return hostPrototypes[name];
  let parentName = PROTOTYPE_PARENT[name];
  if (!parentName) parentName = /^HTML.+Element$/.test(name) && name !== 'HTMLElement' ? 'HTMLElement' : null;
  const target = parentName ? Object.create(hostPrototype(parentName)) : {};
  Object.defineProperty(target, 'constructor', { value: undefined, writable: true, configurable: true });
  const proxy = new Proxy(target, {
    set(object, key, value) {
      if (typeof value === 'function' && typeof key === 'string') {
        try {
          N.method(name, key, value);
        } catch (_) {}
      }
      object[key] = value;
      return true;
    },
  });
  hostPrototypes[name] = proxy;
  return proxy;
}
for (const name of N.classNames().split(',')) N.proto(name, hostPrototype(name));

N.method('EventTarget', 'addEventListener', EventTarget.prototype.addEventListener);
N.method('EventTarget', 'removeEventListener', EventTarget.prototype.removeEventListener);
N.method('EventTarget', 'dispatchEvent', EventTarget.prototype.dispatchEvent);

// ---------------------------------------------------------------------------------------
// AbortController and AbortSignal

const SIGNAL_TOKEN = Symbol('signal');
class AbortSignal extends EventTarget {
  constructor(token) {
    if (token !== SIGNAL_TOKEN) throw new TypeError('Illegal constructor');
    super();
    this.aborted = false;
    this.reason = undefined;
    this.onabort = null;
  }
  throwIfAborted() {
    if (this.aborted) throw this.reason;
  }
  static abort(reason) {
    const signal = new AbortSignal(SIGNAL_TOKEN);
    abortSignal(signal, reason);
    return signal;
  }
  static timeout(milliseconds) {
    const signal = new AbortSignal(SIGNAL_TOKEN);
    hostSetTimeout(() => {
      abortSignal(signal, new DOMException('The operation timed out.', 'TimeoutError'));
    }, toNumber(milliseconds, 0));
    return signal;
  }
  static any(signals) {
    const result = new AbortSignal(SIGNAL_TOKEN);
    for (const signal of signals) {
      if (signal.aborted) {
        abortSignal(result, signal.reason);
        return result;
      }
    }
    for (const signal of signals) {
      signal.addEventListener('abort', () => abortSignal(result, signal.reason));
    }
    return result;
  }
}
function abortSignal(signal, reason) {
  if (signal.aborted) return;
  signal.aborted = true;
  signal.reason = reason === undefined ? new DOMException('signal is aborted without reason', 'AbortError') : reason;
  signal.dispatchEvent(new Event('abort'));
}
class AbortController {
  constructor() {
    this.signal = new AbortSignal(SIGNAL_TOKEN);
  }
  abort(reason) {
    abortSignal(this.signal, reason);
  }
}

// ---------------------------------------------------------------------------------------
// Timers

let timerNesting = 0;
const intervals = new Map();

function timerCallback(callback, args) {
  if (typeof callback === 'string') {
    const source = callback;
    return () => global.eval(source);
  }
  if (!isCallable(callback)) {
    throw new TypeError("Failed to execute 'setTimeout' on 'Window': The callback provided as parameter 1 is not a function.");
  }
  return () => callFunction(callback, global, args);
}
function clampDelay(delay, level) {
  delay = toNumber(delay, 0);
  if (delay < 0) delay = 0;
  if (delay > 2147483647) delay = 2147483647;
  return level >= 5 && delay < 4 ? 4 : delay;
}
function timerHandle(callback, args, delay) {
  const run = timerCallback(callback, args);
  const level = timerNesting;
  return hostSetTimeout(() => {
    const previous = timerNesting;
    timerNesting = level + 1;
    try {
      run();
    } finally {
      timerNesting = previous;
    }
  }, clampDelay(delay, level));
}
function setTimeoutShim(callback, delay, ...args) {
  return timerHandle(callback, args, delay);
}
function setIntervalShim(callback, delay, ...args) {
  const run = timerCallback(callback, args);
  const entry = { handle: 0 };
  let id = 0;
  const period = Math.max(clampDelay(delay, 5), 4);
  const tick = () => {
    entry.handle = hostSetTimeout(tick, period);
    run();
  };
  id = hostSetTimeout(tick, period);
  entry.handle = id;
  intervals.set(id, entry);
  return id;
}
function clearTimerShim(id) {
  const entry = intervals.get(id);
  if (entry) {
    hostClearTimeout(entry.handle);
    intervals.delete(id);
  } else {
    hostClearTimeout(id);
  }
}

let frameId = 0;
let frameCallbacks = [];
let frameScheduled = false;
function runFrame() {
  frameScheduled = false;
  const callbacks = frameCallbacks;
  frameCallbacks = [];
  const time = N.now();
  for (const entry of callbacks) {
    if (entry.cancelled) continue;
    try {
      entry.callback(time);
    } catch (error) {
      reportError(error);
    }
  }
}
function requestAnimationFrame(callback) {
  if (!isCallable(callback)) {
    throw new TypeError("Failed to execute 'requestAnimationFrame' on 'Window': The callback provided as parameter 1 is not a function.");
  }
  const entry = { id: ++frameId, callback, cancelled: false };
  frameCallbacks.push(entry);
  if (!frameScheduled) {
    frameScheduled = true;
    hostSetTimeout(runFrame, 16);
  }
  return entry.id;
}
function cancelAnimationFrame(id) {
  for (const entry of frameCallbacks) {
    if (entry.id === id) entry.cancelled = true;
  }
}

let idleId = 0;
const idleHandles = new Map();
function requestIdleCallback(callback, options) {
  if (!isCallable(callback)) {
    throw new TypeError("Failed to execute 'requestIdleCallback' on 'Window': The callback provided as parameter 1 is not a function.");
  }
  const id = ++idleId;
  const start = N.now();
  const timeout = options && options.timeout > 0 ? Number(options.timeout) : 0;
  idleHandles.set(
    id,
    hostSetTimeout(() => {
      idleHandles.delete(id);
      const deadline = {
        didTimeout: timeout > 0 && N.now() - start >= timeout,
        timeRemaining() {
          return Math.max(0, 50 - (N.now() - start));
        },
      };
      callback(deadline);
    }, 1),
  );
  return id;
}
function cancelIdleCallback(id) {
  const handle = idleHandles.get(id);
  if (handle !== undefined) {
    hostClearTimeout(handle);
    idleHandles.delete(id);
  }
}

// The embedder asks for the next frame time; no state to keep here.

publishAll({
  DOMException,
  Event,
  EventTarget,
  AbortController,
  AbortSignal,
  setTimeout: setTimeoutShim,
  setInterval: setIntervalShim,
  clearTimeout: clearTimerShim,
  clearInterval: clearTimerShim,
  requestAnimationFrame,
  cancelAnimationFrame,
  requestIdleCallback,
  cancelIdleCallback,
  reportError,
});
for (const name of Object.keys(EVENT_CLASSES)) publish(name, EVENT_CLASSES[name]);
