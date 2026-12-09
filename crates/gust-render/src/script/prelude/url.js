// Gust page library, part 3: URL and URLSearchParams (WHATWG URL Standard, trimmed:
// no IDNA/punycode, IPv6 text is kept as typed apart from lowercasing).

const SPECIAL_PORTS = { 'http:': '80', 'https:': '443', 'ws:': '80', 'wss:': '443', 'ftp:': '21', 'file:': '' };

function isSpecialScheme(scheme) {
  return Object.prototype.hasOwnProperty.call(SPECIAL_PORTS, scheme);
}

function hex2(byte) {
  return '%' + (byte < 16 ? '0' : '') + byte.toString(16).toUpperCase();
}

// Percent-encode `text` (as UTF-8) for every code point `keep` rejects.
function percentEncode(text, keep) {
  let out = '';
  for (let i = 0; i < text.length; i++) {
    const unit = text.charCodeAt(i);
    if (unit < 0x80) {
      out += keep(unit) ? text[i] : hex2(unit);
    } else {
      let code = text.codePointAt(i);
      if (code > 0xffff) i++;
      for (const byte of utf8Encode(codePointString(code))) out += hex2(byte);
    }
  }
  return out;
}

const keepFragment = (c) => c > 0x20 && c < 0x7f && c !== 0x22 && c !== 0x3c && c !== 0x3e && c !== 0x60;
const keepQuery = (c) => c > 0x20 && c < 0x7f && c !== 0x22 && c !== 0x23 && c !== 0x3c && c !== 0x3e;
const keepSpecialQuery = (c) => keepQuery(c) && c !== 0x27;
const keepPath = (c) => keepQuery(c) && c !== 0x3f && c !== 0x60 && c !== 0x7b && c !== 0x7d;
const keepUserinfo = (c) =>
  keepPath(c) && c !== 0x2f && c !== 0x3a && c !== 0x3b && c !== 0x3d && c !== 0x40 && (c < 0x5b || c > 0x5e) && c !== 0x7c;
const keepOpaque = (c) => c >= 0x20 && c < 0x7f;
const keepForm = (c) =>
  (c >= 0x30 && c <= 0x39) || (c >= 0x41 && c <= 0x5a) || (c >= 0x61 && c <= 0x7a) || c === 0x2a || c === 0x2d || c === 0x2e || c === 0x5f;

function percentDecodeBytes(text) {
  const bytes = utf8Encode(text);
  const out = [];
  for (let i = 0; i < bytes.length; i++) {
    const byte = bytes[i];
    if (byte === 0x25 && i + 2 < bytes.length + 0 && isHex(bytes[i + 1]) && isHex(bytes[i + 2])) {
      out.push(parseInt(String.fromCharCode(bytes[i + 1], bytes[i + 2]), 16));
      i += 2;
    } else {
      out.push(byte);
    }
  }
  return out;
}
function isHex(byte) {
  return (byte >= 0x30 && byte <= 0x39) || (byte >= 0x41 && byte <= 0x46) || (byte >= 0x61 && byte <= 0x66);
}
function percentDecode(text) {
  return utf8Decode(percentDecodeBytes(text));
}

function invalidUrl(input) {
  return new TypeError(`Failed to construct 'URL': Invalid URL`);
}

function parseIPv4Number(part) {
  if (part === '') return NaN;
  let radix = 10;
  if (/^0[xX]/.test(part)) {
    part = part.slice(2);
    radix = 16;
  } else if (part.length > 1 && part[0] === '0') {
    part = part.slice(1);
    radix = 8;
  }
  if (part === '') return 0;
  const valid = radix === 16 ? /^[0-9a-fA-F]+$/ : radix === 8 ? /^[0-7]+$/ : /^[0-9]+$/;
  return valid.test(part) ? parseInt(part, radix) : NaN;
}

function parseHost(input, special) {
  if (input.startsWith('[')) {
    if (!input.endsWith(']')) return null;
    const inner = input.slice(1, -1).toLowerCase();
    return /^[0-9a-f:.]+$/.test(inner) && inner.indexOf(':') >= 0 ? '[' + inner + ']' : null;
  }
  if (!special) {
    if (/[\u0000\t\n\r #/:<>?@[\\\]^|]/.test(input)) return null;
    return percentEncode(input, (c) => c >= 0x20 && c < 0x7f);
  }
  let host = percentDecode(input).toLowerCase();
  if (host === '' || /[\u0000- #%/:<>?@[\\\]^|\u007f]/.test(host)) return null;
  // IPv4 (decimal, octal and hex parts, 1-4 of them)
  const parts = host.split('.');
  if (parts[parts.length - 1] === '' && parts.length > 1) parts.pop();
  const last = parts[parts.length - 1];
  if (/^[0-9]+$/.test(last) || /^0[xX][0-9a-fA-F]*$/.test(last)) {
    if (parts.length > 4) return null;
    const numbers = parts.map(parseIPv4Number);
    if (numbers.some((n) => n !== n)) return null;
    for (let i = 0; i < numbers.length - 1; i++) if (numbers[i] > 255) return null;
    if (numbers[numbers.length - 1] >= Math.pow(256, 5 - numbers.length)) return null;
    let value = numbers[numbers.length - 1];
    for (let i = 0; i < numbers.length - 1; i++) value += numbers[i] * Math.pow(256, 3 - i);
    const out = [];
    for (let i = 0; i < 4; i++) {
      out.unshift(String(value % 256));
      value = Math.floor(value / 256);
    }
    return out.join('.');
  }
  return host;
}

// Parses `input` against an optional parsed base record. Returns a record or null.
function parseUrl(input, base) {
  input = String(input).replace(/^[\u0000- ]+|[\u0000- ]+$/g, '').replace(/[\t\n\r]/g, '');
  const record = {
    scheme: '',
    username: '',
    password: '',
    host: null,
    port: '',
    path: [],
    opaque: null,
    query: null,
    fragment: null,
  };
  let rest = input;
  const match = /^([a-zA-Z][a-zA-Z0-9+.\-]*):/.exec(rest);
  let special;
  const hashAt = rest.indexOf('#');
  let fragment = null;
  if (hashAt >= 0) {
    fragment = rest.slice(hashAt + 1);
    rest = rest.slice(0, hashAt);
  }
  const finish = (value) => {
    if (fragment !== null) value.fragment = percentEncode(fragment, keepFragment);
    return value;
  };
  const queryAt = (text) => text.indexOf('?');
  const splitQuery = (text, isSpecial) => {
    const at = queryAt(text);
    if (at >= 0) {
      record.query = percentEncode(text.slice(at + 1), isSpecial ? keepSpecialQuery : keepQuery);
      return text.slice(0, at);
    }
    return text;
  };
  const parsePath = (text, isSpecial, startPath) => {
    const segments = text.split(isSpecial ? /[/\\]/ : '/');
    const path = startPath || [];
    for (let i = 0; i < segments.length; i++) {
      const segment = segments[i];
      const lower = segment.toLowerCase();
      const last = i === segments.length - 1;
      if (lower === '..' || lower === '.%2e' || lower === '%2e.' || lower === '%2e%2e') {
        if (path.length) path.pop();
        if (last) path.push('');
      } else if (lower === '.' || lower === '%2e') {
        if (last) path.push('');
      } else {
        path.push(percentEncode(segment, keepPath));
      }
    }
    return path;
  };
  const parseAuthority = (text, isSpecial) => {
    let end = text.search(isSpecial ? /[/\\]/ : /\//);
    let authority = end < 0 ? text : text.slice(0, end);
    const pathPart = end < 0 ? '' : text.slice(end);
    const at = authority.lastIndexOf('@');
    if (at >= 0) {
      const userinfo = authority.slice(0, at);
      authority = authority.slice(at + 1);
      const colon = userinfo.indexOf(':');
      record.username = percentEncode(colon < 0 ? userinfo : userinfo.slice(0, colon), keepUserinfo);
      record.password = colon < 0 ? '' : percentEncode(userinfo.slice(colon + 1), keepUserinfo);
    }
    let hostText = authority;
    let portText = '';
    const bracket = authority.lastIndexOf(']');
    const colon = authority.lastIndexOf(':');
    if (colon > bracket) {
      hostText = authority.slice(0, colon);
      portText = authority.slice(colon + 1);
    }
    if (portText !== '') {
      if (!/^[0-9]+$/.test(portText)) return null;
      const port = parseInt(portText, 10);
      if (port > 65535) return null;
      record.port = String(port) === SPECIAL_PORTS[record.scheme + ':'] ? '' : String(port);
    }
    if (hostText === '') {
      if (isSpecial && record.scheme !== 'file') return null;
      record.host = '';
    } else {
      const host = parseHost(hostText, isSpecial);
      if (host === null) return null;
      record.host = host;
    }
    return pathPart;
  };

  if (match) {
    record.scheme = match[1].toLowerCase();
    special = isSpecialScheme(record.scheme + ':');
    rest = rest.slice(match[0].length);
    const sameScheme = base && base.scheme === record.scheme;
    if (record.scheme === 'file') {
      rest = splitQuery(rest, true);
      if (/^[/\\]{2}/.test(rest)) {
        const afterSlashes = parseAuthority(rest.slice(2), true);
        if (afterSlashes === null) return null;
        record.path = afterSlashes === '' ? [''] : parsePath(afterSlashes.slice(1), true);
        if (record.host === 'localhost') record.host = '';
      } else {
        record.host = base && base.scheme === 'file' ? base.host : '';
        if (/^[/\\]/.test(rest)) {
          record.path = parsePath(rest.slice(1), true);
        } else if (base && base.scheme === 'file' && !base.opaque) {
          const basePath = base.path.slice(0, -1);
          record.path = parsePath(rest, true, basePath);
        } else {
          record.path = parsePath(rest, true);
        }
      }
      return finish(record);
    }
    if (special) {
      if (sameScheme && !/^[/\\]/.test(rest)) {
        // "http:foo" relative to an http base
        return parseUrl(rest + (fragment !== null ? '#' + fragment : ''), base);
      }
      rest = splitQuery(rest, true);
      const afterSlashes = parseAuthority(rest.replace(/^[/\\]*/, ''), true);
      if (afterSlashes === null) return null;
      record.path = afterSlashes === '' ? [''] : parsePath(afterSlashes.slice(1), true);
      return finish(record);
    }
    if (rest.startsWith('//')) {
      rest = splitQuery(rest, false);
      const afterSlashes = parseAuthority(rest.slice(2), false);
      if (afterSlashes === null) return null;
      record.path = afterSlashes === '' ? [] : parsePath(afterSlashes.slice(1), false);
      return finish(record);
    }
    if (rest.startsWith('/')) {
      rest = splitQuery(rest, false);
      record.path = parsePath(rest.slice(1), false);
      return finish(record);
    }
    rest = splitQuery(rest, false);
    record.opaque = percentEncode(rest, keepOpaque);
    return finish(record);
  }

  if (!base) return null;
  if (base.opaque !== null) {
    if (input.startsWith('#') && input.length >= 1 && rest === '') {
      const copy = Object.assign({}, base, { path: base.path.slice() });
      copy.fragment = percentEncode(fragment, keepFragment);
      return copy;
    }
    return null;
  }
  special = isSpecialScheme(base.scheme + ':');
  record.scheme = base.scheme;
  record.username = base.username;
  record.password = base.password;
  record.host = base.host;
  record.port = base.port;
  if (rest === '') {
    record.path = base.path.slice();
    record.query = base.query;
    return finish(record);
  }
  if (rest.startsWith('//') || (special && /^[/\\]{2}/.test(rest))) {
    record.username = '';
    record.password = '';
    record.port = '';
    rest = splitQuery(rest, special);
    const afterSlashes = parseAuthority(rest.slice(2), special);
    if (afterSlashes === null) return null;
    record.path = afterSlashes === '' ? (special ? parsePath('', true) : []) : parsePath(afterSlashes.slice(1), special);
    return finish(record);
  }
  if (rest.startsWith('/') || (special && rest.startsWith('\\'))) {
    rest = splitQuery(rest, special);
    record.path = parsePath(rest.slice(1), special);
    return finish(record);
  }
  if (rest.startsWith('?')) {
    record.path = base.path.slice();
    splitQuery(rest, special);
    return finish(record);
  }
  rest = splitQuery(rest, special);
  const merged = base.path.slice(0, -1);
  record.path = parsePath(rest, special, merged);
  return finish(record);
}

function serializePath(record) {
  if (record.opaque !== null) return record.opaque;
  return record.path.length ? '/' + record.path.join('/') : '';
}
function serializeHost(record) {
  return record.host === null ? '' : record.host + (record.port !== '' ? ':' + record.port : '');
}
function serializeUrl(record, excludeFragment) {
  let out = record.scheme + ':';
  if (record.host !== null) {
    out += '//';
    if (record.username !== '' || record.password !== '') {
      out += record.username;
      if (record.password !== '') out += ':' + record.password;
      out += '@';
    }
    out += serializeHost(record);
  } else if (record.opaque === null && record.path.length > 1 && record.path[0] === '') {
    out += '/.';
  }
  out += serializePath(record);
  if (record.query !== null) out += '?' + record.query;
  if (!excludeFragment && record.fragment !== null) out += '#' + record.fragment;
  return out;
}
function urlOrigin(record) {
  if (record.scheme === 'blob') {
    const inner = parseUrl(serializePath(record));
    return inner && (inner.scheme === 'http' || inner.scheme === 'https') ? urlOrigin(inner) : 'null';
  }
  if (isSpecialScheme(record.scheme + ':') && record.scheme !== 'file') {
    return record.scheme + '://' + serializeHost(record);
  }
  return 'null';
}

const RECORD = Symbol('urlRecord');
const PARAMS = Symbol('urlParams');
const OWNER = Symbol('paramsOwner');
const LIST = Symbol('paramsList');
const blobUrls = new Map();

function formUrlencode(text) {
  return percentEncode(String(text), keepForm).replace(/%20/g, '+');
}
function parseQueryString(text) {
  const list = [];
  for (const piece of text.split('&')) {
    if (piece === '') continue;
    const eq = piece.indexOf('=');
    const name = eq < 0 ? piece : piece.slice(0, eq);
    const value = eq < 0 ? '' : piece.slice(eq + 1);
    list.push([percentDecode(name.replace(/\+/g, ' ')), percentDecode(value.replace(/\+/g, ' '))]);
  }
  return list;
}

class URLSearchParams {
  constructor(init) {
    Object.defineProperty(this, LIST, { value: [], writable: true });
    Object.defineProperty(this, OWNER, { value: null, writable: true });
    if (init === undefined || init === null) return;
    if (typeof init === 'object' || typeof init === 'function') {
      if (typeof init[Symbol.iterator] === 'function') {
        for (const pair of init) {
          const entry = Array.from(pair);
          if (entry.length !== 2) {
            throw new TypeError("Failed to construct 'URLSearchParams': Each query pair must be an iterable [name, value] tuple");
          }
          this[LIST].push([String(entry[0]), String(entry[1])]);
        }
      } else {
        for (const key of Object.keys(init)) this[LIST].push([key, String(init[key])]);
      }
    } else {
      const text = String(init);
      this[LIST] = parseQueryString(text.startsWith('?') ? text.slice(1) : text);
    }
  }
  get size() {
    return this[LIST].length;
  }
  _update() {
    const owner = this[OWNER];
    if (owner) {
      const text = this.toString();
      owner[RECORD].query = text === '' ? null : text;
    }
  }
  append(name, value) {
    this[LIST].push([String(name), String(value)]);
    this._update();
  }
  delete(name, value) {
    name = String(name);
    this[LIST] = this[LIST].filter((pair) => !(pair[0] === name && (value === undefined || pair[1] === String(value))));
    this._update();
  }
  get(name) {
    name = String(name);
    for (const pair of this[LIST]) if (pair[0] === name) return pair[1];
    return null;
  }
  getAll(name) {
    name = String(name);
    return this[LIST].filter((pair) => pair[0] === name).map((pair) => pair[1]);
  }
  has(name, value) {
    name = String(name);
    return this[LIST].some((pair) => pair[0] === name && (value === undefined || pair[1] === String(value)));
  }
  set(name, value) {
    name = String(name);
    value = String(value);
    let found = false;
    const next = [];
    for (const pair of this[LIST]) {
      if (pair[0] === name) {
        if (!found) {
          found = true;
          next.push([name, value]);
        }
      } else {
        next.push(pair);
      }
    }
    if (!found) next.push([name, value]);
    this[LIST] = next;
    this._update();
  }
  sort() {
    const indexed = this[LIST].map((pair, index) => [pair, index]);
    indexed.sort((a, b) => (a[0][0] < b[0][0] ? -1 : a[0][0] > b[0][0] ? 1 : a[1] - b[1]));
    this[LIST] = indexed.map((entry) => entry[0]);
    this._update();
  }
  forEach(callback, thisArg) {
    for (const pair of this[LIST].slice()) callback.call(thisArg, pair[1], pair[0], this);
  }
  keys() {
    return this[LIST].map((pair) => pair[0])[Symbol.iterator]();
  }
  values() {
    return this[LIST].map((pair) => pair[1])[Symbol.iterator]();
  }
  entries() {
    return this[LIST].map((pair) => [pair[0], pair[1]])[Symbol.iterator]();
  }
  [Symbol.iterator]() {
    return this.entries();
  }
  toString() {
    return this[LIST].map((pair) => formUrlencode(pair[0]) + '=' + formUrlencode(pair[1])).join('&');
  }
}

class URL {
  constructor(url, base) {
    if (arguments.length === 0) {
      throw new TypeError("Failed to construct 'URL': 1 argument required, but only 0 present.");
    }
    let baseRecord = null;
    if (base !== undefined) {
      baseRecord = base instanceof URL ? base[RECORD] : parseUrl(String(base));
      if (!baseRecord) throw invalidUrl(url);
    }
    const record = parseUrl(String(url), baseRecord);
    if (!record) throw invalidUrl(url);
    Object.defineProperty(this, RECORD, { value: record, writable: true });
    Object.defineProperty(this, PARAMS, { value: null, writable: true });
  }
  static canParse(url, base) {
    try {
      new URL(url, base);
      return true;
    } catch (_) {
      return false;
    }
  }
  static parse(url, base) {
    try {
      return new URL(url, base);
    } catch (_) {
      return null;
    }
  }
  static createObjectURL(object) {
    if (object instanceof Blob) {
      const id = 'blob:' + urlOrigin(documentUrlRecord()) + '/' + randomUuid();
      blobUrls.set(id, object);
      return id;
    }
    return N.mseUrl.createObjectURL(object);
  }
  static revokeObjectURL(url) {
    if (blobUrls.has(String(url))) blobUrls.delete(String(url));
    else N.mseUrl.revokeObjectURL(url);
  }
  get href() {
    return serializeUrl(this[RECORD]);
  }
  set href(value) {
    const record = parseUrl(String(value));
    if (!record) throw invalidUrl(value);
    this[RECORD] = record;
    if (this[PARAMS]) this[PARAMS][LIST] = parseQueryString(record.query || '');
  }
  get origin() {
    return urlOrigin(this[RECORD]);
  }
  get protocol() {
    return this[RECORD].scheme + ':';
  }
  set protocol(value) {
    const scheme = String(value).replace(/:.*$/, '').toLowerCase();
    if (!/^[a-z][a-z0-9+.\-]*$/.test(scheme)) return;
    if (isSpecialScheme(scheme + ':') !== isSpecialScheme(this[RECORD].scheme + ':')) return;
    this[RECORD].scheme = scheme;
    if (this[RECORD].port === SPECIAL_PORTS[scheme + ':']) this[RECORD].port = '';
  }
  get username() {
    return this[RECORD].username;
  }
  set username(value) {
    if (this[RECORD].host === null || this[RECORD].host === '') return;
    this[RECORD].username = percentEncode(String(value), keepUserinfo);
  }
  get password() {
    return this[RECORD].password;
  }
  set password(value) {
    if (this[RECORD].host === null || this[RECORD].host === '') return;
    this[RECORD].password = percentEncode(String(value), keepUserinfo);
  }
  get host() {
    return serializeHost(this[RECORD]);
  }
  set host(value) {
    const record = this[RECORD];
    if (record.opaque !== null) return;
    const match = /^([^/?#\\]*)/.exec(String(value));
    let text = match[1];
    let port = null;
    const colon = text.lastIndexOf(':');
    if (colon > text.lastIndexOf(']') && /^[0-9]*$/.test(text.slice(colon + 1))) {
      port = text.slice(colon + 1);
      text = text.slice(0, colon);
    }
    const host = parseHost(text, isSpecialScheme(record.scheme + ':'));
    if (host === null || (host === '' && isSpecialScheme(record.scheme + ':'))) return;
    record.host = host;
    if (port !== null && port !== '') this.port = port;
  }
  get hostname() {
    return this[RECORD].host === null ? '' : this[RECORD].host;
  }
  set hostname(value) {
    const record = this[RECORD];
    if (record.opaque !== null) return;
    const host = parseHost(String(value).replace(/[:/?#\\].*$/, ''), isSpecialScheme(record.scheme + ':'));
    if (host === null || (host === '' && isSpecialScheme(record.scheme + ':'))) return;
    record.host = host;
  }
  get port() {
    return this[RECORD].port;
  }
  set port(value) {
    const record = this[RECORD];
    if (record.host === null || record.host === '' || record.scheme === 'file') return;
    value = String(value);
    if (value === '') {
      record.port = '';
      return;
    }
    const digits = /^[0-9]+/.exec(value);
    if (!digits) return;
    const port = parseInt(digits[0], 10);
    if (port > 65535) return;
    record.port = String(port) === SPECIAL_PORTS[record.scheme + ':'] ? '' : String(port);
  }
  get pathname() {
    return serializePath(this[RECORD]);
  }
  set pathname(value) {
    const record = this[RECORD];
    if (record.opaque !== null) return;
    const special = isSpecialScheme(record.scheme + ':');
    const clone = parseUrl(record.scheme + '://h' + (String(value).startsWith('/') || (special && String(value).startsWith('\\')) ? '' : '/') + String(value).replace(/[?#]/g, (c) => (c === '?' ? '%3F' : '%23')));
    if (clone) record.path = clone.path;
  }
  get search() {
    const query = this[RECORD].query;
    return query === null || query === '' ? '' : '?' + query;
  }
  set search(value) {
    const record = this[RECORD];
    value = String(value);
    if (value === '') {
      record.query = null;
    } else {
      record.query = percentEncode(value.startsWith('?') ? value.slice(1) : value, isSpecialScheme(record.scheme + ':') ? keepSpecialQuery : keepQuery);
    }
    if (this[PARAMS]) this[PARAMS][LIST] = parseQueryString(record.query || '');
  }
  get searchParams() {
    if (!this[PARAMS]) {
      const params = new URLSearchParams(this[RECORD].query || '');
      params[OWNER] = this;
      this[PARAMS] = params;
    }
    return this[PARAMS];
  }
  get hash() {
    const fragment = this[RECORD].fragment;
    return fragment === null || fragment === '' ? '' : '#' + fragment;
  }
  set hash(value) {
    value = String(value);
    this[RECORD].fragment = value === '' ? null : percentEncode(value.startsWith('#') ? value.slice(1) : value, keepFragment);
  }
  toString() {
    return this.href;
  }
  toJSON() {
    return this.href;
  }
}

const PAGE = JSON.parse(N.pageInfo());
let currentUrl = PAGE.url;
function documentUrl() {
  return currentUrl;
}
function documentUrlRecord() {
  return parseUrl(currentUrl) || parseUrl('about:blank');
}

function resolveUrl(input, baseHref) {
  const base = baseHref ? parseUrl(baseHref) : null;
  const record = parseUrl(String(input), base);
  return record ? serializeUrl(record) : null;
}

publishAll({ URL, URLSearchParams });
