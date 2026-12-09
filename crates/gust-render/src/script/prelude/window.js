// Gust page library, part 6: the window-level platform. console, performance, location,
// history, screen, navigator, storage, structuredClone, messaging, matchMedia and the
// small globals pages probe for.

// ---------------------------------------------------------------------------------------
// console

const consoleCounts = {};
const consoleTimers = {};
let consoleIndent = '';

function describe(value, depth) {
  const type = typeof value;
  if (type === 'string') return depth ? JSON.stringify(value) : value;
  if (type === 'function') return String(value).split('\n')[0];
  if (type === 'symbol') return String(value);
  if (value === null || type !== 'object') return String(value);
  if (depth > 2) return Array.isArray(value) ? '[Array]' : '[Object]';
  try {
    if (value instanceof Error) return value.stack ? String(value.stack) : String(value);
    if (Array.isArray(value)) return '[' + value.map((item) => describe(item, depth + 1)).join(', ') + ']';
    const keys = Object.keys(value);
    return '{' + keys.slice(0, 20).map((key) => key + ': ' + describe(value[key], depth + 1)).join(', ') + '}';
  } catch (_) {
    return '[object]';
  }
}

function formatLog(args) {
  if (!args.length) return '';
  let first = args[0];
  let index = 1;
  let out = '';
  if (typeof first === 'string' && first.indexOf('%') >= 0) {
    out = first.replace(/%([sdifoOjc%])/g, (match, code) => {
      if (code === '%') return '%';
      if (index >= args.length) return match;
      const value = args[index++];
      switch (code) {
        case 's': return typeof value === 'string' ? value : describe(value, 1);
        case 'd':
        case 'i': return typeof value === 'object' && value !== null ? 'NaN' : String(code === 'i' ? parseInt(value, 10) : Number(value));
        case 'f': return String(parseFloat(value));
        case 'c': return '';
        default: return describe(value, 1);
      }
    });
  } else {
    out = describe(first, 0);
  }
  for (; index < args.length; index++) out += ' ' + describe(args[index], 0);
  return out;
}

function emit(level) {
  return function (...args) {
    const text = formatLog(args);
    N.log(level, consoleIndent ? consoleIndent + text.replace(/\n/g, '\n' + consoleIndent) : text);
  };
}

const consoleObject = {
  log: emit('log'),
  info: emit('info'),
  warn: emit('warn'),
  error: emit('error'),
  debug: emit('debug'),
  trace: function (...args) {
    N.log('trace', formatLog(args) || 'trace');
  },
  assert: function (condition, ...args) {
    if (!condition) N.log('error', 'Assertion failed' + (args.length ? ': ' + formatLog(args) : ''));
  },
  clear: function () {},
  count: function (label = 'default') {
    label = String(label);
    consoleCounts[label] = (consoleCounts[label] || 0) + 1;
    N.log('log', label + ': ' + consoleCounts[label]);
  },
  countReset: function (label = 'default') {
    consoleCounts[String(label)] = 0;
  },
  dir: emit('log'),
  dirxml: emit('log'),
  group: function (...args) {
    if (args.length) N.log('log', consoleIndent + formatLog(args));
    consoleIndent += '  ';
  },
  groupCollapsed: function (...args) {
    consoleObject.group(...args);
  },
  groupEnd: function () {
    consoleIndent = consoleIndent.slice(2);
  },
  table: function (data) {
    N.log('log', describe(data, 0));
  },
  time: function (label = 'default') {
    consoleTimers[String(label)] = N.now();
  },
  timeEnd: function (label = 'default') {
    label = String(label);
    if (label in consoleTimers) {
      N.log('log', label + ': ' + (N.now() - consoleTimers[label]).toFixed(3) + 'ms');
      delete consoleTimers[label];
    }
  },
  timeLog: function (label = 'default', ...args) {
    label = String(label);
    if (label in consoleTimers) {
      N.log('log', label + ': ' + (N.now() - consoleTimers[label]).toFixed(3) + 'ms' + (args.length ? ' ' + formatLog(args) : ''));
    }
  },
  timeStamp: function () {},
  profile: function () {},
  profileEnd: function () {},
};
publish('console', consoleObject);

// ---------------------------------------------------------------------------------------
// performance

class PerformanceEntry {
  constructor(name, entryType, startTime, duration) {
    this.name = name;
    this.entryType = entryType;
    this.startTime = startTime;
    this.duration = duration;
  }
  toJSON() {
    return { name: this.name, entryType: this.entryType, startTime: this.startTime, duration: this.duration };
  }
}
class PerformanceMark extends PerformanceEntry {
  constructor(name, options) {
    super(name, 'mark', options && options.startTime !== undefined ? options.startTime : N.now(), 0);
    this.detail = options && options.detail !== undefined ? options.detail : null;
  }
}
class PerformanceMeasure extends PerformanceEntry {
  constructor(name, start, duration, detail) {
    super(name, 'measure', start, duration);
    this.detail = detail === undefined ? null : detail;
  }
}
class PerformanceResourceTiming extends PerformanceEntry {
  constructor(name, initiatorType, start, end, size) {
    super(name, 'resource', start, end - start);
    this.initiatorType = initiatorType;
    this.nextHopProtocol = 'h2';
    this.fetchStart = start;
    this.requestStart = start;
    this.responseStart = end;
    this.responseEnd = end;
    this.transferSize = size;
    this.encodedBodySize = size;
    this.decodedBodySize = size;
  }
}
class PerformanceNavigationTiming extends PerformanceEntry {
  constructor() {
    super(documentUrl(), 'navigation', 0, N.now());
    this.initiatorType = 'navigation';
    this.type = 'navigate';
    this.redirectCount = 0;
    this.domContentLoadedEventStart = 0;
    this.domContentLoadedEventEnd = 0;
    this.loadEventStart = 0;
    this.loadEventEnd = 0;
    this.domInteractive = 0;
    this.domComplete = 0;
    this.responseStart = 0;
    this.responseEnd = 0;
    this.requestStart = 0;
    this.fetchStart = 0;
  }
}
class PerformancePaintTiming extends PerformanceEntry {
  constructor(name, start) {
    super(name, 'paint', start, 0);
  }
}

const performanceEntries = [];
const performanceObservers = [];
const PERFORMANCE_TYPES = ['mark', 'measure', 'navigation', 'paint', 'resource'];

function recordEntry(entry) {
  if (performanceEntries.length < 1000) performanceEntries.push(entry);
  for (const observer of performanceObservers) observer._offer(entry);
}
// Called by the network layer when a request completes.
function recordResource(url, initiatorType, start, size) {
  recordEntry(new PerformanceResourceTiming(url, initiatorType, start, N.now(), size));
}

class PerformanceObserverEntryList {
  constructor(entries) {
    Object.defineProperty(this, '_entries', { value: entries });
  }
  getEntries() {
    return this._entries.slice();
  }
  getEntriesByType(type) {
    return this._entries.filter((entry) => entry.entryType === type);
  }
  getEntriesByName(name, type) {
    return this._entries.filter((entry) => entry.name === name && (type === undefined || entry.entryType === type));
  }
}

class PerformanceObserver {
  constructor(callback) {
    if (typeof callback !== 'function') {
      throw new TypeError("Failed to construct 'PerformanceObserver': The callback provided as parameter 1 is not a function.");
    }
    Object.defineProperty(this, '_callback', { value: callback });
    Object.defineProperty(this, '_types', { value: [], writable: true });
    Object.defineProperty(this, '_queue', { value: [], writable: true });
    Object.defineProperty(this, '_scheduled', { value: false, writable: true });
  }
  static get supportedEntryTypes() {
    return PERFORMANCE_TYPES.slice();
  }
  observe(options) {
    options = options || {};
    const types = options.entryTypes ? Array.from(options.entryTypes) : options.type ? [options.type] : [];
    if (!types.length) throw new TypeError("Failed to execute 'observe' on 'PerformanceObserver': either an 'entryTypes' or 'type' member must be present.");
    this._types = options.entryTypes ? types : this._types.concat(types);
    if (performanceObservers.indexOf(this) < 0) performanceObservers.push(this);
    if (options.buffered) {
      for (const entry of performanceEntries) if (types.indexOf(entry.entryType) >= 0) this._queue.push(entry);
      this._schedule();
    }
  }
  disconnect() {
    const at = performanceObservers.indexOf(this);
    if (at >= 0) performanceObservers.splice(at, 1);
    this._queue = [];
  }
  takeRecords() {
    const out = this._queue;
    this._queue = [];
    return out;
  }
  _offer(entry) {
    if (this._types.indexOf(entry.entryType) >= 0) {
      this._queue.push(entry);
      this._schedule();
    }
  }
  _schedule() {
    if (this._scheduled || !this._queue.length) return;
    this._scheduled = true;
    hostSetTimeout(() => {
      this._scheduled = false;
      const entries = this.takeRecords();
      if (entries.length) {
        try {
          this._callback.call(this, new PerformanceObserverEntryList(entries), this);
        } catch (error) {
          reportError(error);
        }
      }
    }, 0);
  }
}

const TIME_ORIGIN = N.timeOrigin();
const navigationEntry = new PerformanceNavigationTiming();
performanceEntries.push(navigationEntry);

class Performance extends EventTarget {
  constructor() {
    super();
  }
  get timeOrigin() {
    return TIME_ORIGIN;
  }
  get timing() {
    const t = Math.round(TIME_ORIGIN);
    return {
      navigationStart: t, unloadEventStart: 0, unloadEventEnd: 0, redirectStart: 0, redirectEnd: 0,
      fetchStart: t, domainLookupStart: t, domainLookupEnd: t, connectStart: t, connectEnd: t,
      secureConnectionStart: 0, requestStart: t, responseStart: t, responseEnd: t,
      domLoading: t, domInteractive: t, domContentLoadedEventStart: t, domContentLoadedEventEnd: t,
      domComplete: t, loadEventStart: t, loadEventEnd: t,
    };
  }
  get navigation() {
    return { type: 0, redirectCount: 0, TYPE_NAVIGATE: 0, TYPE_RELOAD: 1, TYPE_BACK_FORWARD: 2, TYPE_RESERVED: 255 };
  }
  get memory() {
    return { jsHeapSizeLimit: 2147483648, totalJSHeapSize: 33554432, usedJSHeapSize: 16777216 };
  }
  now() {
    return N.now();
  }
  mark(name, options) {
    const mark = new PerformanceMark(String(name), options);
    recordEntry(mark);
    return mark;
  }
  measure(name, startOrOptions, end) {
    let start = 0;
    let stop = N.now();
    let detail;
    const lookup = (value) => {
      if (typeof value === 'number') return value;
      for (let i = performanceEntries.length - 1; i >= 0; i--) {
        if (performanceEntries[i].entryType === 'mark' && performanceEntries[i].name === value) return performanceEntries[i].startTime;
      }
      throw new DOMException(`Failed to execute 'measure' on 'Performance': The mark '${value}' does not exist.`, 'SyntaxError');
    };
    if (isObjectLike(startOrOptions) && typeof startOrOptions !== 'function') {
      if (startOrOptions.start !== undefined) start = lookup(startOrOptions.start);
      if (startOrOptions.end !== undefined) stop = lookup(startOrOptions.end);
      else if (startOrOptions.duration !== undefined) stop = start + Number(startOrOptions.duration);
      detail = startOrOptions.detail;
    } else {
      if (startOrOptions !== undefined) start = lookup(startOrOptions);
      if (end !== undefined) stop = lookup(end);
    }
    const measure = new PerformanceMeasure(String(name), start, stop - start, detail);
    recordEntry(measure);
    return measure;
  }
  clearMarks(name) {
    removeEntries('mark', name);
  }
  clearMeasures(name) {
    removeEntries('measure', name);
  }
  clearResourceTimings() {
    removeEntries('resource');
  }
  setResourceTimingBufferSize() {}
  getEntries() {
    return performanceEntries.slice();
  }
  getEntriesByType(type) {
    return performanceEntries.filter((entry) => entry.entryType === type);
  }
  getEntriesByName(name, type) {
    return performanceEntries.filter((entry) => entry.name === name && (type === undefined || entry.entryType === type));
  }
  toJSON() {
    return { timeOrigin: TIME_ORIGIN, timing: this.timing, navigation: this.navigation };
  }
}
function removeEntries(type, name) {
  for (let i = performanceEntries.length - 1; i >= 0; i--) {
    const entry = performanceEntries[i];
    if (entry.entryType === type && (name === undefined || entry.name === name)) performanceEntries.splice(i, 1);
  }
}
const performanceObject = new Performance();
performanceEntries.push(new PerformancePaintTiming('first-paint', N.now()));
performanceEntries.push(new PerformancePaintTiming('first-contentful-paint', N.now()));

// ---------------------------------------------------------------------------------------
// structuredClone

function dataCloneError(what) {
  return new DOMException(`${what} could not be cloned.`, 'DataCloneError');
}
function cloneValue(value, seen) {
  const type = typeof value;
  if (type === 'function') throw dataCloneError(String(value).split('\n')[0]);
  if (type === 'symbol') throw dataCloneError('Symbol()');
  if (value === null || type !== 'object') return value;
  if (seen.has(value)) return seen.get(value);
  if (N.id(value) >= 0) throw dataCloneError('#<Object>');
  let out;
  if (Array.isArray(value)) {
    out = new Array(value.length);
    seen.set(value, out);
    for (let i = 0; i < value.length; i++) if (i in value) out[i] = cloneValue(value[i], seen);
    return out;
  }
  if (typeof Date === 'function' && value instanceof Date) return new Date(value.getTime());
  if (typeof RegExp === 'function' && value instanceof RegExp) return new RegExp(value.source, value.flags);
  if (typeof Map === 'function' && value instanceof Map) {
    out = new Map();
    seen.set(value, out);
    value.forEach((item, key) => out.set(cloneValue(key, seen), cloneValue(item, seen)));
    return out;
  }
  if (typeof Set === 'function' && value instanceof Set) {
    out = new Set();
    seen.set(value, out);
    value.forEach((item) => out.add(cloneValue(item, seen)));
    return out;
  }
  if (value instanceof ArrayBuffer) return toArrayBuffer(Array.from(new Uint8Array(value)));
  if (value.buffer instanceof ArrayBuffer) {
    const copy = new value.constructor(value.length);
    for (let i = 0; i < copy.length; i++) copy[i] = value[i];
    seen.set(value, copy);
    return copy;
  }
  if (value instanceof Error) {
    out = new (global[value.name] && typeof global[value.name] === 'function' ? global[value.name] : Error)(value.message);
    seen.set(value, out);
    return out;
  }
  if (value instanceof Blob) {
    const blob = new (value instanceof File ? File : Blob)(value instanceof File ? [value, value.name] : [value], value instanceof File ? { type: value.type } : { type: value.type });
    return blob;
  }
  out = {};
  seen.set(value, out);
  for (const key of Object.keys(value)) out[key] = cloneValue(value[key], seen);
  return out;
}
function structuredCloneImpl(value, options) {
  if (arguments.length === 0) {
    throw new TypeError("Failed to execute 'structuredClone' on 'Window': 1 argument required, but only 0 present.");
  }
  return cloneValue(value, new Map());
}

// ---------------------------------------------------------------------------------------
// location and history

function currentRecord() {
  return documentUrlRecord();
}
function fireHashChange(oldUrl, newUrl) {
  global.dispatchEvent(new HashChangeEvent('hashchange', { oldURL: oldUrl, newURL: newUrl }));
}

const historyEntries = [{ url: currentUrl, state: null }];
let historyIndex = 0;

// Navigates to `target`: same-document when only the fragment changes, otherwise the
// embedder is asked to load the page.
function navigate(target, options) {
  options = options || {};
  const record = parseUrl(String(target), currentRecord());
  if (!record) throw new DOMException(`Failed to execute 'assign' on 'Location': '${target}' is not a valid URL.`, 'SyntaxError');
  const href = serializeUrl(record);
  const current = currentRecord();
  const sameDocument =
    !options.reload && serializeUrl(record, true) === serializeUrl(current, true) && record.fragment !== null;
  if (sameDocument) {
    const old = currentUrl;
    if (href === old) return;
    currentUrl = href;
    if (options.replace) historyEntries[historyIndex] = { url: href, state: null };
    else {
      historyEntries.splice(historyIndex + 1);
      historyEntries.push({ url: href, state: null });
      historyIndex++;
    }
    hostSetTimeout(() => {
      global.dispatchEvent(new PopStateEvent('popstate', { state: null }));
      fireHashChange(old, href);
    }, 0);
    return;
  }
  N.navigate(href, !!options.replace, !!options.reload);
}

class Location {
  constructor(token) {
    if (token !== LOCATION_TOKEN) throw new TypeError('Illegal constructor');
  }
  get href() {
    return currentUrl;
  }
  set href(value) {
    navigate(value);
  }
  get origin() {
    return urlOrigin(currentRecord());
  }
  get protocol() {
    return currentRecord().scheme + ':';
  }
  set protocol(value) {
    const url = new URL(currentUrl);
    url.protocol = value;
    navigate(url.href);
  }
  get host() {
    return serializeHost(currentRecord());
  }
  set host(value) {
    const url = new URL(currentUrl);
    url.host = value;
    navigate(url.href);
  }
  get hostname() {
    const record = currentRecord();
    return record.host === null ? '' : record.host;
  }
  set hostname(value) {
    const url = new URL(currentUrl);
    url.hostname = value;
    navigate(url.href);
  }
  get port() {
    return currentRecord().port;
  }
  set port(value) {
    const url = new URL(currentUrl);
    url.port = value;
    navigate(url.href);
  }
  get pathname() {
    return serializePath(currentRecord());
  }
  set pathname(value) {
    const url = new URL(currentUrl);
    url.pathname = value;
    navigate(url.href);
  }
  get search() {
    const query = currentRecord().query;
    return query === null || query === '' ? '' : '?' + query;
  }
  set search(value) {
    const url = new URL(currentUrl);
    url.search = value;
    navigate(url.href);
  }
  get hash() {
    const fragment = currentRecord().fragment;
    return fragment === null || fragment === '' ? '' : '#' + fragment;
  }
  set hash(value) {
    const url = new URL(currentUrl);
    url.hash = value;
    navigate(url.href);
  }
  get ancestorOrigins() {
    return [];
  }
  assign(url) {
    navigate(url);
  }
  replace(url) {
    navigate(url, { replace: true });
  }
  reload() {
    navigate(currentUrl, { reload: true, replace: true });
  }
  toString() {
    return currentUrl;
  }
  toJSON() {
    return currentUrl;
  }
}
const LOCATION_TOKEN = Symbol('location');
const locationObject = new Location(LOCATION_TOKEN);

function sameOriginUrl(url) {
  if (url === undefined || url === null) return currentUrl;
  const record = parseUrl(String(url), currentRecord());
  if (!record) throw new DOMException(`Failed to parse URL from ${url}`, 'SecurityError');
  const current = currentRecord();
  if (urlOrigin(record) !== urlOrigin(current) && !(record.scheme === current.scheme && record.opaque !== null)) {
    throw new DOMException(`A history state object with URL '${url}' cannot be created in a document with origin '${urlOrigin(current)}'.`, 'SecurityError');
  }
  return serializeUrl(record);
}

class History {
  constructor() {
    Object.defineProperty(this, '_restoration', { value: 'auto', writable: true });
  }
  get length() {
    return historyEntries.length;
  }
  get state() {
    return historyEntries[historyIndex].state;
  }
  get scrollRestoration() {
    return this._restoration;
  }
  set scrollRestoration(value) {
    if (value === 'auto' || value === 'manual') this._restoration = value;
  }
  pushState(state, title, url) {
    const next = sameOriginUrl(url);
    const clone = cloneValue(state === undefined ? null : state, new Map());
    historyEntries.splice(historyIndex + 1);
    historyEntries.push({ url: next, state: clone });
    historyIndex++;
    currentUrl = next;
  }
  replaceState(state, title, url) {
    const next = sameOriginUrl(url);
    historyEntries[historyIndex] = { url: next, state: cloneValue(state === undefined ? null : state, new Map()) };
    currentUrl = next;
  }
  go(delta) {
    delta = Math.trunc(Number(delta)) || 0;
    if (delta === 0) {
      navigate(currentUrl, { reload: true, replace: true });
      return;
    }
    hostSetTimeout(() => {
      const target = historyIndex + delta;
      if (target < 0 || target >= historyEntries.length) return;
      const old = currentUrl;
      historyIndex = target;
      const entry = historyEntries[target];
      currentUrl = entry.url;
      global.dispatchEvent(new PopStateEvent('popstate', { state: entry.state }));
      if (old.split('#')[0] === entry.url.split('#')[0] && old !== entry.url) fireHashChange(old, entry.url);
    }, 0);
  }
  back() {
    this.go(-1);
  }
  forward() {
    this.go(1);
  }
}
const historyObject = new History();

// ---------------------------------------------------------------------------------------
// screen, visual viewport, navigator

let viewportWidth = PAGE.width;
let viewportHeight = PAGE.height;
let devicePixelRatioValue = PAGE.scale;
let scrollPositionX = 0;
let scrollPositionY = 0;

class ScreenOrientation extends EventTarget {
  get type() {
    return viewportWidth >= viewportHeight ? 'landscape-primary' : 'portrait-primary';
  }
  get angle() {
    return 0;
  }
  lock() {
    return Promise.reject(new DOMException('Screen orientation lock is not supported.', 'NotSupportedError'));
  }
  unlock() {}
}
class Screen {
  constructor() {
    Object.defineProperty(this, 'orientation', { value: new ScreenOrientation(), enumerable: true });
  }
  get width() {
    return Math.round(viewportWidth);
  }
  get height() {
    return Math.round(viewportHeight);
  }
  get availWidth() {
    return Math.round(viewportWidth);
  }
  get availHeight() {
    return Math.round(viewportHeight);
  }
  get availLeft() {
    return 0;
  }
  get availTop() {
    return 0;
  }
  get colorDepth() {
    return 24;
  }
  get pixelDepth() {
    return 24;
  }
}
const screenObject = new Screen();

class VisualViewport extends EventTarget {
  get width() {
    return viewportWidth;
  }
  get height() {
    return viewportHeight;
  }
  get scale() {
    return 1;
  }
  get offsetLeft() {
    return 0;
  }
  get offsetTop() {
    return 0;
  }
  get pageLeft() {
    return scrollPositionX;
  }
  get pageTop() {
    return scrollPositionY;
  }
}
const visualViewportObject = new VisualViewport();

function resolved(value) {
  return () => Promise.resolve(value);
}
function rejected(name, message) {
  return () => Promise.reject(new DOMException(message, name));
}
class NetworkInformation extends EventTarget {
  get effectiveType() {
    return '4g';
  }
  get type() {
    return 'wifi';
  }
  get downlink() {
    return 10;
  }
  get rtt() {
    return 50;
  }
  get saveData() {
    return false;
  }
}
class PermissionStatus extends EventTarget {
  constructor(name, state) {
    super();
    this.name = name;
    this.state = state;
    this.onchange = null;
  }
}

const navigatorProperties = {
  userAgent: PAGE.userAgent,
  appVersion: PAGE.userAgent.replace(/^Mozilla\//, ''),
  appName: 'Netscape',
  appCodeName: 'Mozilla',
  product: 'Gecko',
  productSub: '20030107',
  platform: 'MacIntel',
  vendor: 'Apple Computer, Inc.',
  vendorSub: '',
  cookieEnabled: true,
  onLine: true,
  hardwareConcurrency: 4,
  deviceMemory: 8,
  maxTouchPoints: 0,
  doNotTrack: null,
  webdriver: false,
  pdfViewerEnabled: false,
  plugins: [],
  mimeTypes: [],
  javaEnabled: () => false,
  vibrate: () => false,
  sendBeacon: (url, data) => sendBeacon(url, data),
  mediaDevices: {
    enumerateDevices: resolved([]),
    getUserMedia: rejected('NotAllowedError', 'Permission denied'),
    getDisplayMedia: rejected('NotAllowedError', 'Permission denied'),
    getSupportedConstraints: () => ({}),
    addEventListener() {},
    removeEventListener() {},
  },
  mediaCapabilities: {
    decodingInfo: resolved({ supported: true, smooth: true, powerEfficient: true }),
    encodingInfo: resolved({ supported: false, smooth: false, powerEfficient: false }),
  },
  connection: new NetworkInformation(),
  storage: {
    estimate: resolved({ quota: 1073741824, usage: 0 }),
    persist: resolved(false),
    persisted: resolved(false),
    getDirectory: rejected('SecurityError', 'Access to the file system is denied'),
  },
  permissions: {
    query(descriptor) {
      const name = descriptor && descriptor.name ? String(descriptor.name) : '';
      return Promise.resolve(new PermissionStatus(name, name === 'notifications' ? 'denied' : 'prompt'));
    },
  },
  clipboard: Object.assign(new EventTarget(), {
    writeText: resolved(undefined),
    write: resolved(undefined),
    readText: rejected('NotAllowedError', 'Read permission denied.'),
    read: rejected('NotAllowedError', 'Read permission denied.'),
  }),
  userAgentData: {
    brands: [{ brand: 'Gust', version: '0' }],
    mobile: false,
    platform: 'macOS',
    getHighEntropyValues: (hints) => Promise.resolve({ brands: [{ brand: 'Gust', version: '0' }], mobile: false, platform: 'macOS', platformVersion: '15.0.0', architecture: 'arm', bitness: '64', model: '', uaFullVersion: '0.1' }),
    toJSON() {
      return { brands: this.brands, mobile: this.mobile, platform: this.platform };
    },
  },
  geolocation: {
    getCurrentPosition(success, error) {
      if (typeof error === 'function') hostSetTimeout(() => error({ code: 1, message: 'User denied Geolocation', PERMISSION_DENIED: 1, POSITION_UNAVAILABLE: 2, TIMEOUT: 3 }), 0);
    },
    watchPosition(success, error) {
      this.getCurrentPosition(success, error);
      return 1;
    },
    clearWatch() {},
  },
  serviceWorker: {
    controller: null,
    ready: new Promise(() => {}),
    register: rejected('SecurityError', 'Service workers are not supported.'),
    getRegistration: resolved(undefined),
    getRegistrations: resolved([]),
    startMessages() {},
    addEventListener() {},
    removeEventListener() {},
  },
  getBattery: resolved({ charging: true, chargingTime: 0, dischargingTime: Infinity, level: 1, addEventListener() {}, removeEventListener() {} }),
  requestMediaKeySystemAccess: rejected('NotSupportedError', 'Key system is not supported'),
  getGamepads: () => [],
  canShare: () => false,
  share: rejected('NotAllowedError', 'Share is not allowed'),
};
for (const key of Object.keys(navigatorProperties)) navigator[key] = navigatorProperties[key];

// ---------------------------------------------------------------------------------------
// Storage

const STORAGE_STATE = Symbol('storageState');
const STORAGE_QUOTA = 5 * 1024 * 1024;

class Storage {
  constructor() {
    throw new TypeError('Illegal constructor');
  }
  get length() {
    return this[STORAGE_STATE].map.size;
  }
  key(index) {
    const keys = Array.from(this[STORAGE_STATE].map.keys());
    index = Math.trunc(Number(index));
    return index >= 0 && index < keys.length ? keys[index] : null;
  }
  getItem(key) {
    const map = this[STORAGE_STATE].map;
    key = String(key);
    return map.has(key) ? map.get(key) : null;
  }
  setItem(key, value) {
    if (arguments.length < 2) {
      throw new TypeError(`Failed to execute 'setItem' on 'Storage': 2 arguments required, but only ${arguments.length} present.`);
    }
    const state = this[STORAGE_STATE];
    key = String(key);
    value = String(value);
    const old = state.map.get(key);
    if (old === value) return;
    let size = 0;
    state.map.forEach((v, k) => {
      size += (k.length + v.length) * 2;
    });
    size += (key.length + value.length) * 2 - (old === undefined ? 0 : (key.length + old.length) * 2);
    if (size > STORAGE_QUOTA) {
      throw new DOMException(`Failed to execute 'setItem' on 'Storage': Setting the value of '${key}' exceeded the quota.`, 'QuotaExceededError');
    }
    state.map.set(key, value);
    if (state.persist) N.storage('set', key, value);
  }
  removeItem(key) {
    const state = this[STORAGE_STATE];
    key = String(key);
    if (state.map.delete(key) && state.persist) N.storage('remove', key);
  }
  clear() {
    const state = this[STORAGE_STATE];
    if (state.map.size) {
      state.map.clear();
      if (state.persist) N.storage('clear');
    }
  }
}

function createStorage(entries, persist) {
  const target = Object.create(Storage.prototype);
  const state = { map: new Map(entries), persist };
  Object.defineProperty(target, STORAGE_STATE, { value: state });
  return new Proxy(target, {
    get(object, key, receiver) {
      if (typeof key === 'symbol' || key in Storage.prototype) return Reflect.get(object, key, receiver);
      return state.map.has(key) ? state.map.get(key) : undefined;
    },
    set(object, key, value) {
      if (typeof key === 'symbol' || key in Storage.prototype) return false;
      object.setItem(key, value);
      return true;
    },
    deleteProperty(object, key) {
      if (typeof key === 'string') object.removeItem(key);
      return true;
    },
    has(object, key) {
      return typeof key === 'string' && state.map.has(key) ? true : key in object;
    },
    ownKeys() {
      return Array.from(state.map.keys());
    },
    getOwnPropertyDescriptor(object, key) {
      return state.map.has(key)
        ? { value: state.map.get(key), writable: true, enumerable: true, configurable: true }
        : undefined;
    },
  });
}
const localStorageObject = createStorage(PAGE.local, true);
const sessionStorageObject = createStorage([], false);

// ---------------------------------------------------------------------------------------
// Messaging

function originOfPage() {
  return urlOrigin(currentRecord());
}

class MessagePort extends EventTarget {
  constructor(token) {
    super();
    if (token !== PORT_TOKEN) throw new TypeError('Illegal constructor');
    Object.defineProperty(this, '_peer', { value: null, writable: true });
    Object.defineProperty(this, '_started', { value: false, writable: true });
    Object.defineProperty(this, '_queue', { value: [], writable: true });
    Object.defineProperty(this, '_onmessage', { value: null, writable: true });
    Object.defineProperty(this, '_closed', { value: false, writable: true });
  }
  get onmessage() {
    return this._onmessage;
  }
  set onmessage(handler) {
    this._onmessage = typeof handler === 'function' ? handler : null;
    if (this._onmessage) this.start();
  }
  postMessage(message) {
    const peer = this._peer;
    if (!peer || this._closed) return;
    const data = cloneValue(message, new Map());
    peer._queue.push(data);
    if (peer._started) peer._drain();
  }
  start() {
    if (this._started) return;
    this._started = true;
    this._drain();
  }
  close() {
    this._closed = true;
    if (this._peer) this._peer._peer = null;
    this._peer = null;
  }
  _drain() {
    if (this._draining || !this._queue.length) return;
    this._draining = true;
    hostSetTimeout(() => {
      this._draining = false;
      const items = this._queue;
      this._queue = [];
      for (const data of items) {
        this.dispatchEvent(new MessageEvent('message', { data, origin: '', lastEventId: '', source: null, ports: [] }));
      }
    }, 0);
  }
}
const PORT_TOKEN = Symbol('port');
class MessageChannel {
  constructor() {
    const a = new MessagePort(PORT_TOKEN);
    const b = new MessagePort(PORT_TOKEN);
    a._peer = b;
    b._peer = a;
    this.port1 = a;
    this.port2 = b;
  }
}

const broadcastChannels = [];
class BroadcastChannel extends EventTarget {
  constructor(name) {
    super();
    if (arguments.length === 0) throw new TypeError("Failed to construct 'BroadcastChannel': 1 argument required, but only 0 present.");
    this.name = String(name);
    this.onmessage = null;
    this.onmessageerror = null;
    Object.defineProperty(this, '_closed', { value: false, writable: true });
    broadcastChannels.push(this);
  }
  postMessage(message) {
    if (this._closed) throw new DOMException('Channel is closed', 'InvalidStateError');
    const data = cloneValue(message, new Map());
    for (const channel of broadcastChannels.slice()) {
      if (channel === this || channel._closed || channel.name !== this.name) continue;
      hostSetTimeout(() => {
        if (channel._closed) return;
        channel.dispatchEvent(new MessageEvent('message', { data, origin: originOfPage() }));
      }, 0);
    }
  }
  close() {
    this._closed = true;
    const at = broadcastChannels.indexOf(this);
    if (at >= 0) broadcastChannels.splice(at, 1);
  }
}

function postMessageImpl(message, targetOrigin) {
  if (arguments.length === 0) {
    throw new TypeError("Failed to execute 'postMessage' on 'Window': 1 argument required, but only 0 present.");
  }
  let origin = '*';
  if (typeof targetOrigin === 'string') origin = targetOrigin;
  else if (isObjectLike(targetOrigin) && targetOrigin.targetOrigin !== undefined) origin = String(targetOrigin.targetOrigin);
  if (origin !== '*' && origin !== '/' && origin !== originOfPage()) return;
  const data = cloneValue(message, new Map());
  hostSetTimeout(() => {
    global.dispatchEvent(new MessageEvent('message', { data, origin: originOfPage(), source: global, lastEventId: '', ports: [] }));
  }, 0);
}

// ---------------------------------------------------------------------------------------
// matchMedia

function lengthToPx(text) {
  const match = /^(-?[\d.]+)(px|em|rem|pt|cm|mm|in)?$/.exec(String(text).trim());
  if (!match) return NaN;
  const value = parseFloat(match[1]);
  switch (match[2]) {
    case 'em':
    case 'rem': return value * 16;
    case 'pt': return (value * 96) / 72;
    case 'cm': return (value * 96) / 2.54;
    case 'mm': return (value * 96) / 25.4;
    case 'in': return value * 96;
    default: return value;
  }
}

function evaluateFeature(feature) {
  const colon = feature.indexOf(':');
  let name = (colon < 0 ? feature : feature.slice(0, colon)).trim().toLowerCase();
  const value = colon < 0 ? null : feature.slice(colon + 1).trim().toLowerCase();
  // Range syntax: (width >= 600px), (400px <= width <= 700px)
  const range = /^(?:([\d.]+\w*)\s*(<=|>=|<|>|=)\s*)?(width|height|aspect-ratio|resolution)\s*(?:(<=|>=|<|>|=)\s*([\d.]+\w*(?:\s*\/\s*[\d.]+)?))?$/.exec(name);
  if (colon < 0 && range) {
    const measured = { width: viewportWidth, height: viewportHeight, 'aspect-ratio': viewportWidth / viewportHeight, resolution: devicePixelRatioValue * 96 }[range[3]];
    const parse = (text) => (range[3] === 'aspect-ratio' ? (text.indexOf('/') >= 0 ? text.split('/').reduce((a, b) => parseFloat(a) / parseFloat(b)) : parseFloat(text)) : lengthToPx(text));
    const compare = (a, op, b) => (op === '<' ? a < b : op === '<=' ? a <= b : op === '>' ? a > b : op === '>=' ? a >= b : a === b);
    let ok = true;
    if (range[1]) ok = ok && compare(parse(range[1]), range[2], measured);
    if (range[4]) ok = ok && compare(measured, range[4], parse(range[5]));
    return ok;
  }
  if (colon < 0) {
    switch (name) {
      case 'color': return true;
      case 'hover': case 'any-hover': return false;
      case 'pointer': case 'any-pointer': return true;
      case 'width': case 'height': return true;
      case 'grid': return false;
      default: return false;
    }
  }
  const prefix = /^(min|max)-/.exec(name);
  if (prefix) name = name.slice(4);
  const compare = (measured, wanted) => (prefix ? (prefix[1] === 'min' ? measured >= wanted : measured <= wanted) : measured === wanted);
  switch (name) {
    case 'width': return compare(viewportWidth, lengthToPx(value));
    case 'height': return compare(viewportHeight, lengthToPx(value));
    case 'device-width': return compare(viewportWidth, lengthToPx(value));
    case 'device-height': return compare(viewportHeight, lengthToPx(value));
    case 'aspect-ratio':
    case 'device-aspect-ratio': {
      const parts = value.split('/');
      return compare(viewportWidth / viewportHeight, parts.length === 2 ? parseFloat(parts[0]) / parseFloat(parts[1]) : parseFloat(value));
    }
    case 'resolution': {
      const number = parseFloat(value);
      const dppx = /dpi$/.test(value) ? number / 96 : /dpcm$/.test(value) ? number / 37.8 : number;
      return compare(devicePixelRatioValue, dppx);
    }
    case 'orientation': return value === (viewportWidth >= viewportHeight ? 'landscape' : 'portrait');
    case 'prefers-color-scheme': return value === (colorSchemeDark ? 'dark' : 'light');
    case 'prefers-reduced-motion': return value === 'no-preference';
    case 'prefers-reduced-data': return value === 'no-preference';
    case 'prefers-contrast': return value === 'no-preference';
    case 'prefers-reduced-transparency': return value === 'no-preference';
    case 'forced-colors': return value === 'none';
    case 'inverted-colors': return value === 'none';
    case 'hover':
    case 'any-hover': return value === 'none';
    case 'pointer':
    case 'any-pointer': return value === 'fine';
    case 'display-mode': return value === 'browser';
    case 'color': return compare(8, parseFloat(value));
    case 'color-gamut': return value === 'srgb';
    case 'dynamic-range': return value === 'standard';
    case 'scripting': return value === 'enabled';
    case 'update': return value === 'fast';
    default: return false;
  }
}

function evaluateMediaQuery(text) {
  const queries = String(text).split(',');
  for (let query of queries) {
    query = query.trim().toLowerCase();
    if (query === '') return true;
    let negate = false;
    if (/^not\s/.test(query)) {
      negate = true;
      query = query.slice(4).trim();
    }
    query = query.replace(/^only\s+/, '');
    let ok = true;
    const features = [];
    const base = query.replace(/\(([^()]*(?:\([^()]*\)[^()]*)*)\)/g, (match, inner) => {
      features.push(inner);
      return ' ';
    });
    for (const word of base.split(/\s+/)) {
      if (word === '' || word === 'and') continue;
      if (word === 'all' || word === 'screen') continue;
      if (word === 'print' || word === 'speech' || word === 'tty' || word === 'tv' || word === 'projection' || word === 'handheld' || word === 'braille' || word === 'embossed' || word === 'aural') ok = false;
      else if (word === 'or') continue;
      else ok = false;
    }
    if (ok) for (const feature of features) ok = ok && evaluateFeature(feature);
    if (negate ? !ok : ok) return true;
  }
  return false;
}

const mediaQueryLists = [];
let colorSchemeDark = !!PAGE.dark;

class MediaQueryList extends EventTarget {
  constructor(media) {
    super();
    Object.defineProperty(this, '_media', { value: String(media) });
    Object.defineProperty(this, '_matches', { value: evaluateMediaQuery(media), writable: true });
    this.onchange = null;
    mediaQueryLists.push(this);
  }
  get media() {
    return this._media;
  }
  get matches() {
    return this._matches;
  }
  addListener(listener) {
    if (listener) this.addEventListener('change', listener);
  }
  removeListener(listener) {
    if (listener) this.removeEventListener('change', listener);
  }
  _refresh() {
    const next = evaluateMediaQuery(this._media);
    if (next !== this._matches) {
      this._matches = next;
      this.dispatchEvent(new MediaQueryListEvent('change', { media: this._media, matches: next }));
    }
  }
}
function matchMediaImpl(query) {
  if (arguments.length === 0) {
    throw new TypeError("Failed to execute 'matchMedia' on 'Window': 1 argument required, but only 0 present.");
  }
  // Keep the list bounded; pages create one per call.
  if (mediaQueryLists.length > 512) mediaQueryLists.splice(0, 256);
  return new MediaQueryList(query);
}

// ---------------------------------------------------------------------------------------
// scrolling and window controls

function scrollToImpl(x, y) {
  let left = scrollPositionX;
  let top = scrollPositionY;
  if (isObjectLike(x)) {
    if (x.left !== undefined) left = Number(x.left) || 0;
    if (x.top !== undefined) top = Number(x.top) || 0;
  } else if (arguments.length >= 2) {
    left = Number(x) || 0;
    top = Number(y) || 0;
  }
  left = Math.max(0, left);
  top = Math.max(0, top);
  if (left === scrollPositionX && top === scrollPositionY) return;
  scrollPositionX = left;
  scrollPositionY = top;
  global.scrollX = global.pageXOffset = left;
  global.scrollY = global.pageYOffset = top;
  hostSetTimeout(() => global.dispatchEvent(new Event('scroll')), 0);
}
function scrollByImpl(x, y) {
  if (isObjectLike(x)) scrollToImpl({ left: scrollPositionX + (Number(x.left) || 0), top: scrollPositionY + (Number(x.top) || 0) });
  else scrollToImpl(scrollPositionX + (Number(x) || 0), scrollPositionY + (Number(y) || 0));
}

function openImpl(url, target) {
  if (target === '_self' && url !== undefined) navigate(url);
  return null;
}

class IDBRequest extends EventTarget {
  constructor() {
    super();
    this.result = undefined;
    this.error = null;
    this.readyState = 'pending';
    this.onsuccess = null;
    this.onerror = null;
    this.onupgradeneeded = null;
    this.onblocked = null;
  }
}
const indexedDBObject = {
  open() {
    const request = new IDBRequest();
    hostSetTimeout(() => {
      request.readyState = 'done';
      request.error = new DOMException('IndexedDB is not available.', 'InvalidStateError');
      request.dispatchEvent(new Event('error', { cancelable: true }));
    }, 0);
    return request;
  },
  deleteDatabase() {
    const request = new IDBRequest();
    hostSetTimeout(() => {
      request.readyState = 'done';
      request.dispatchEvent(new Event('success'));
    }, 0);
    return request;
  },
  databases: resolved([]),
  cmp: (a, b) => (a < b ? -1 : a > b ? 1 : 0),
};
const cachesObject = {
  open: rejected('SecurityError', 'The Cache API is not available.'),
  has: resolved(false),
  keys: resolved([]),
  delete: resolved(false),
  match: resolved(undefined),
};

class Notification extends EventTarget {
  constructor(title) {
    super();
    this.title = String(title);
  }
  static get permission() {
    return 'denied';
  }
  static requestPermission() {
    return Promise.resolve('denied');
  }
  close() {}
}

// Image, Audio and Option constructors
function Image(width, height) {
  const image = document.createElement('img');
  if (width !== undefined) image.setAttribute('width', String(width));
  if (height !== undefined) image.setAttribute('height', String(height));
  return image;
}
function Audio(src) {
  const audio = document.createElement('audio');
  if (src !== undefined) audio.setAttribute('src', String(src));
  return audio;
}
function Option(text, value, defaultSelected, selected) {
  const option = document.createElement('option');
  if (text !== undefined) option.textContent = String(text);
  if (value !== undefined) option.setAttribute('value', String(value));
  if (defaultSelected) option.setAttribute('selected', '');
  return option;
}

// ---------------------------------------------------------------------------------------
// lifecycle hooks the embedder drives

N.entry('viewport', function (width, height, scale) {
  const resized = width !== viewportWidth || height !== viewportHeight;
  viewportWidth = width;
  viewportHeight = height;
  devicePixelRatioValue = scale;
  global.innerWidth = global.outerWidth = width;
  global.innerHeight = global.outerHeight = height;
  global.devicePixelRatio = scale;
  if (resized) {
    global.dispatchEvent(new Event('resize'));
    visualViewportObject.dispatchEvent(new Event('resize'));
    if (typeof screenObject.orientation.dispatchEvent === 'function') screenObject.orientation.dispatchEvent(new Event('change'));
  }
  for (const list of mediaQueryLists.slice()) list._refresh();
});
N.entry('colorScheme', function (dark) {
  colorSchemeDark = !!dark;
  for (const list of mediaQueryLists.slice()) list._refresh();
});
function loadResource(node, url) {
  let target;
  try {
    target = new URL(url, currentUrl).href;
  } catch (_) {
    hostSetTimeout(() => node.dispatchEvent(new Event('error')), 0);
    return;
  }
  if (/^data:/i.test(target)) {
    hostSetTimeout(() => node.dispatchEvent(new Event('load')), 0);
    return;
  }
  global.fetch(target, { mode: 'no-cors' }).then(
    (response) => node.dispatchEvent(new Event(response.ok || response.type === 'opaque' ? 'load' : 'error')),
    () => node.dispatchEvent(new Event('error'))
  );
}
N.entry('accessorSet', function (owner, name, value, id) {
  if (owner === 'node') {
    if (name === 'src' && String(value) !== '') loadResource(N.dom('node', String(id)), String(value));
    return;
  }
  if (name === 'location') navigate(String(value));
});
publishAll({
  window: global,
  top: global,
  parent: global,
  frames: global,
  location: locationObject,
  Location,
  history: historyObject,
  History,
  screen: screenObject,
  Screen,
  ScreenOrientation,
  visualViewport: visualViewportObject,
  VisualViewport,
  performance: performanceObject,
  Performance,
  PerformanceEntry,
  PerformanceMark,
  PerformanceMeasure,
  PerformanceNavigationTiming,
  PerformancePaintTiming,
  PerformanceResourceTiming,
  PerformanceObserver,
  PerformanceObserverEntryList,
  localStorage: localStorageObject,
  sessionStorage: sessionStorageObject,
  Storage,
  indexedDB: indexedDBObject,
  IDBRequest,
  caches: cachesObject,
  structuredClone: structuredCloneImpl,
  MessagePort,
  MessageChannel,
  BroadcastChannel,
  postMessage: postMessageImpl,
  MediaQueryList,
  MediaQueryListEvent,
  matchMedia: matchMediaImpl,
  Notification,
  Image,
  Audio,
  Option,
  innerWidth: viewportWidth,
  innerHeight: viewportHeight,
  outerWidth: viewportWidth,
  outerHeight: viewportHeight,
  devicePixelRatio: devicePixelRatioValue,
  scrollX: 0,
  scrollY: 0,
  pageXOffset: 0,
  pageYOffset: 0,
  screenX: 0,
  screenY: 0,
  screenLeft: 0,
  screenTop: 0,
  name: '',
  closed: false,
  isSecureContext: /^https:|^http:\/\/(localhost|127\.0\.0\.1)/.test(PAGE.url),
  length: 0,
  opener: null,
  frameElement: null,
  origin: originOfPage(),
  scrollTo: scrollToImpl,
  scroll: scrollToImpl,
  scrollBy: scrollByImpl,
  open: openImpl,
  close() {},
  focus() {},
  blur() {},
  stop() {},
  print() {},
  alert() {},
  confirm: () => false,
  prompt: () => null,
  createImageBitmap: rejected('InvalidStateError', 'The source image could not be decoded.'),
});
N.globalAlias('addEventListener', (...args) => global.addEventListener(...args));
N.globalAlias('removeEventListener', (...args) => global.removeEventListener(...args));
N.globalAlias('dispatchEvent', (...args) => global.dispatchEvent(...args));
document.location = locationObject;
// Assigning window.location / document.location navigates; register last so the stores
// above still land.
N.accessor('window', 'location');
N.accessor('document', 'location');
