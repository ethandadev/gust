// Gust page library, part 5: streams, Headers, Request, Response, fetch, XMLHttpRequest.
//
// The renderer cannot open sockets. A request is described to the host (`N.netSend`), the
// embedder performs it and answers with `ScriptState::complete_net_request`, which calls the
// `netDone` entry below. Response bodies stay in Rust until a body method asks for them.

// ---------------------------------------------------------------------------------------
// Streams

const STREAM = Symbol('stream');

class ReadableStreamDefaultController {
  constructor(stream) {
    Object.defineProperty(this, STREAM, { value: stream });
  }
  get desiredSize() {
    const s = this[STREAM][STREAM];
    if (s.errored) return null;
    if (s.closeRequested) return 0;
    return s.highWaterMark - s.queue.length;
  }
  enqueue(chunk) {
    const s = this[STREAM][STREAM];
    if (s.closeRequested || s.errored) {
      throw new TypeError('Cannot enqueue a chunk into a closed or errored stream');
    }
    if (s.pending.length) {
      s.pending.shift().resolve({ value: chunk, done: false });
    } else {
      s.queue.push(chunk);
    }
  }
  close() {
    const s = this[STREAM][STREAM];
    if (s.closeRequested || s.errored) throw new TypeError('Cannot close a closed or errored stream');
    s.closeRequested = true;
    if (!s.queue.length) finishStream(this[STREAM]);
  }
  error(reason) {
    errorStream(this[STREAM], reason);
  }
}

function finishStream(stream) {
  const s = stream[STREAM];
  s.closed = true;
  while (s.pending.length) s.pending.shift().resolve({ value: undefined, done: true });
  if (s.reader) s.reader._closedResolve();
}
function errorStream(stream, reason) {
  const s = stream[STREAM];
  if (s.errored || s.closed) return;
  s.errored = true;
  s.error = reason;
  s.queue = [];
  while (s.pending.length) s.pending.shift().reject(reason);
  if (s.reader) s.reader._closedReject(reason);
}
function pullStream(stream) {
  const s = stream[STREAM];
  if (s.pulling || !s.started || s.closed || s.errored || s.closeRequested || !s.source.pull) return;
  if (!s.pending.length && s.queue.length >= s.highWaterMark) return;
  s.pulling = true;
  Promise.resolve()
    .then(() => s.source.pull(s.controller))
    .then(
      () => {
        s.pulling = false;
        pullStream(stream);
      },
      (error) => {
        s.pulling = false;
        errorStream(stream, error);
      },
    );
}

class ReadableStreamDefaultReader {
  constructor(stream) {
    if (!(stream instanceof ReadableStream)) throw new TypeError('Failed to construct ReadableStreamDefaultReader');
    if (stream[STREAM].reader) throw new TypeError('ReadableStreamDefaultReader constructor can only accept readable streams that are not yet locked to a reader');
    stream[STREAM].reader = this;
    Object.defineProperty(this, STREAM, { value: stream });
    let resolve;
    let reject;
    this.closed = new Promise((a, b) => {
      resolve = a;
      reject = b;
    });
    this.closed.catch(() => {});
    Object.defineProperty(this, '_closedResolve', { value: resolve });
    Object.defineProperty(this, '_closedReject', { value: reject });
    if (stream[STREAM].closed) resolve();
    if (stream[STREAM].errored) reject(stream[STREAM].error);
  }
  read() {
    const stream = this[STREAM];
    const s = stream[STREAM];
    if (s.reader !== this) return Promise.reject(new TypeError('This readable stream reader has been released and cannot be used to read from its previous owner stream'));
    if (s.queue.length) {
      const value = s.queue.shift();
      if (s.closeRequested && !s.queue.length) finishStream(stream);
      else pullStream(stream);
      return Promise.resolve({ value, done: false });
    }
    if (s.errored) return Promise.reject(s.error);
    if (s.closed) return Promise.resolve({ value: undefined, done: true });
    return new Promise((resolve, reject) => {
      s.pending.push({ resolve, reject });
      pullStream(stream);
    });
  }
  releaseLock() {
    const s = this[STREAM][STREAM];
    if (s.reader === this) s.reader = null;
  }
  cancel(reason) {
    return cancelStream(this[STREAM], reason);
  }
}

function cancelStream(stream, reason) {
  const s = stream[STREAM];
  if (s.errored) return Promise.reject(s.error);
  s.queue = [];
  const wasOpen = !s.closed;
  s.closeRequested = true;
  finishStream(stream);
  if (wasOpen && s.source.cancel) {
    try {
      return Promise.resolve(s.source.cancel(reason)).then(() => undefined);
    } catch (error) {
      return Promise.reject(error);
    }
  }
  return Promise.resolve();
}

class ReadableStream {
  constructor(source, strategy) {
    source = source || {};
    const stream = this;
    const state = {
      queue: [],
      pending: [],
      closed: false,
      closeRequested: false,
      errored: false,
      error: undefined,
      reader: null,
      pulling: false,
      started: false,
      source,
      highWaterMark: strategy && strategy.highWaterMark !== undefined ? strategy.highWaterMark : 1,
      controller: null,
    };
    Object.defineProperty(this, STREAM, { value: state });
    state.controller = new ReadableStreamDefaultController(this);
    let started;
    try {
      started = Promise.resolve(source.start ? source.start(state.controller) : undefined);
    } catch (error) {
      started = Promise.reject(error);
    }
    started.then(
      () => {
        state.started = true;
        pullStream(stream);
      },
      (error) => errorStream(stream, error),
    );
  }
  get locked() {
    return !!this[STREAM].reader;
  }
  getReader() {
    return new ReadableStreamDefaultReader(this);
  }
  cancel(reason) {
    if (this.locked) return Promise.reject(new TypeError('Cannot cancel a stream that already has a reader'));
    return cancelStream(this, reason);
  }
  tee() {
    const reader = this.getReader();
    const controllers = [];
    const branch = () =>
      new ReadableStream({
        start(controller) {
          controllers.push(controller);
        },
        pull() {
          return reader.read().then((result) => {
            for (const controller of controllers) {
              try {
                if (result.done) controller.close();
                else controller.enqueue(result.value);
              } catch (_) {}
            }
          });
        },
      });
    return [branch(), branch()];
  }
  pipeTo(destination, options) {
    const reader = this.getReader();
    const writer = destination.getWriter();
    const pump = () =>
      reader.read().then((result) => {
        if (result.done) return options && options.preventClose ? undefined : writer.close();
        return writer.write(result.value).then(pump);
      });
    return pump().then(
      () => {
        reader.releaseLock();
        writer.releaseLock();
      },
      (error) => {
        reader.releaseLock();
        writer.releaseLock();
        throw error;
      },
    );
  }
  pipeThrough(pair, options) {
    this.pipeTo(pair.writable, options).catch(() => {});
    return pair.readable;
  }
  values() {
    const reader = this.getReader();
    return {
      next() {
        return reader.read();
      },
      return() {
        reader.releaseLock();
        return Promise.resolve({ value: undefined, done: true });
      },
      [Symbol.asyncIterator]() {
        return this;
      },
    };
  }
  [Symbol.asyncIterator]() {
    return this.values();
  }
  static from(iterable) {
    const iterator = iterable[Symbol.asyncIterator] ? iterable[Symbol.asyncIterator]() : iterable[Symbol.iterator]();
    return new ReadableStream({
      pull(controller) {
        return Promise.resolve(iterator.next()).then((result) => {
          if (result.done) controller.close();
          else controller.enqueue(result.value);
        });
      },
    });
  }
}

class WritableStreamDefaultWriter {
  constructor(stream) {
    if (stream._locked) throw new TypeError('Failed to execute getWriter: stream is locked');
    stream._locked = true;
    Object.defineProperty(this, '_stream', { value: stream });
    this.closed = stream._closedPromise;
    this.ready = Promise.resolve();
  }
  get desiredSize() {
    return this._stream._errored ? null : 1;
  }
  write(chunk) {
    return this._stream._write(chunk);
  }
  close() {
    return this._stream._close();
  }
  abort(reason) {
    return this._stream._abort(reason);
  }
  releaseLock() {
    this._stream._locked = false;
  }
}

class WritableStream {
  constructor(sink, strategy) {
    sink = sink || {};
    Object.defineProperty(this, '_sink', { value: sink });
    Object.defineProperty(this, '_locked', { value: false, writable: true });
    Object.defineProperty(this, '_errored', { value: false, writable: true });
    Object.defineProperty(this, '_error', { value: undefined, writable: true });
    Object.defineProperty(this, '_chain', { value: Promise.resolve(), writable: true });
    let resolve;
    let reject;
    Object.defineProperty(this, '_closedPromise', {
      value: new Promise((a, b) => {
        resolve = a;
        reject = b;
      }),
    });
    this._closedPromise.catch(() => {});
    Object.defineProperty(this, '_closedResolve', { value: resolve });
    Object.defineProperty(this, '_closedReject', { value: reject });
    const controller = {
      error: (reason) => {
        this._errored = true;
        this._error = reason;
        this._closedReject(reason);
      },
      signal: new AbortController().signal,
    };
    Object.defineProperty(this, '_controller', { value: controller });
    this._chain = Promise.resolve().then(() => (sink.start ? sink.start(controller) : undefined));
    this._chain.catch((error) => controller.error(error));
  }
  get locked() {
    return this._locked;
  }
  getWriter() {
    return new WritableStreamDefaultWriter(this);
  }
  _write(chunk) {
    if (this._errored) return Promise.reject(this._error);
    const next = this._chain.then(() => (this._sink.write ? this._sink.write(chunk, this._controller) : undefined));
    this._chain = next.then(
      () => undefined,
      (error) => {
        this._controller.error(error);
      },
    );
    return next;
  }
  _close() {
    const next = this._chain.then(() => (this._sink.close ? this._sink.close() : undefined));
    this._chain = next.then(() => this._closedResolve(), (error) => this._controller.error(error));
    return next;
  }
  _abort(reason) {
    this._errored = true;
    this._error = reason;
    this._closedReject(reason);
    return Promise.resolve(this._sink.abort ? this._sink.abort(reason) : undefined);
  }
  abort(reason) {
    if (this._locked) return Promise.reject(new TypeError('Cannot abort a stream that already has a writer'));
    return this._abort(reason);
  }
  close() {
    if (this._locked) return Promise.reject(new TypeError('Cannot close a stream that already has a writer'));
    return this._close();
  }
}

class TransformStream {
  constructor(transformer) {
    transformer = transformer || {};
    let readableController;
    this.readable = new ReadableStream({
      start(controller) {
        readableController = controller;
      },
    });
    const controller = {
      enqueue: (chunk) => readableController.enqueue(chunk),
      error: (reason) => readableController.error(reason),
      terminate: () => readableController.close(),
    };
    if (transformer.start) transformer.start(controller);
    this.writable = new WritableStream({
      write(chunk) {
        return transformer.transform ? transformer.transform(chunk, controller) : controller.enqueue(chunk);
      },
      close() {
        const done = transformer.flush ? transformer.flush(controller) : undefined;
        return Promise.resolve(done).then(() => {
          try {
            readableController.close();
          } catch (_) {}
        });
      },
      abort(reason) {
        readableController.error(reason);
      },
    });
  }
}

class TextDecoderStream {
  constructor(label, options) {
    const decoder = new TextDecoder(label, options);
    const transform = new TransformStream({
      transform(chunk, controller) {
        const text = decoder.decode(chunk, { stream: true });
        if (text) controller.enqueue(text);
      },
      flush(controller) {
        const text = decoder.decode();
        if (text) controller.enqueue(text);
      },
    });
    this.encoding = decoder.encoding;
    this.fatal = decoder.fatal;
    this.ignoreBOM = decoder.ignoreBOM;
    this.readable = transform.readable;
    this.writable = transform.writable;
  }
}
class TextEncoderStream {
  constructor() {
    const encoder = new TextEncoder();
    const transform = new TransformStream({
      transform(chunk, controller) {
        controller.enqueue(encoder.encode(chunk));
      },
    });
    this.encoding = 'utf-8';
    this.readable = transform.readable;
    this.writable = transform.writable;
  }
}

function streamBytes(stream) {
  const reader = stream.getReader();
  let all = [];
  const pump = () =>
    reader.read().then((result) => {
      if (result.done) return all;
      const chunk = bytesOf(result.value);
      if (chunk === null) throw new TypeError('Received a non-byte chunk from the stream');
      all = all.concat(chunk);
      return pump();
    });
  return pump();
}

// ---------------------------------------------------------------------------------------
// Headers

const HEADER_LIST = Symbol('headers');
const HEADER_GUARD = Symbol('headerGuard');

function normalizeHeaderName(name) {
  name = String(name);
  if (!/^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/.test(name)) {
    throw new TypeError(`Failed to execute 'Headers': Invalid name`);
  }
  return name.toLowerCase();
}
function normalizeHeaderValue(value) {
  return String(value).replace(/^[\t\n\r ]+|[\t\n\r ]+$/g, '');
}

class Headers {
  constructor(init) {
    Object.defineProperty(this, HEADER_LIST, { value: [], writable: true });
    Object.defineProperty(this, HEADER_GUARD, { value: 'none', writable: true });
    if (init === undefined || init === null) return;
    if (init instanceof Headers) {
      for (const pair of init[HEADER_LIST]) this[HEADER_LIST].push([pair[0], pair[1]]);
    } else if (isObjectLike(init) && typeof init[Symbol.iterator] === 'function') {
      for (const pair of init) {
        const entry = Array.from(pair);
        if (entry.length !== 2) throw new TypeError("Failed to construct 'Headers': Invalid value");
        this.append(entry[0], entry[1]);
      }
    } else if (isObjectLike(init)) {
      for (const key of Object.keys(init)) this.append(key, init[key]);
    } else {
      throw new TypeError("Failed to construct 'Headers': The provided value is not of type '(record<ByteString, ByteString> or sequence<sequence<ByteString>>)'.");
    }
  }
  append(name, value) {
    this[HEADER_LIST].push([normalizeHeaderName(name), normalizeHeaderValue(value)]);
  }
  delete(name) {
    name = normalizeHeaderName(name);
    this[HEADER_LIST] = this[HEADER_LIST].filter((pair) => pair[0] !== name);
  }
  get(name) {
    name = normalizeHeaderName(name);
    const values = [];
    for (const pair of this[HEADER_LIST]) if (pair[0] === name) values.push(pair[1]);
    return values.length ? values.join(', ') : null;
  }
  getSetCookie() {
    return this[HEADER_LIST].filter((pair) => pair[0] === 'set-cookie').map((pair) => pair[1]);
  }
  has(name) {
    name = normalizeHeaderName(name);
    return this[HEADER_LIST].some((pair) => pair[0] === name);
  }
  set(name, value) {
    name = normalizeHeaderName(name);
    value = normalizeHeaderValue(value);
    let placed = false;
    const next = [];
    for (const pair of this[HEADER_LIST]) {
      if (pair[0] === name) {
        if (!placed) {
          placed = true;
          next.push([name, value]);
        }
      } else {
        next.push(pair);
      }
    }
    if (!placed) next.push([name, value]);
    this[HEADER_LIST] = next;
  }
  _sorted() {
    const combined = [];
    const names = [];
    for (const pair of this[HEADER_LIST]) if (names.indexOf(pair[0]) < 0) names.push(pair[0]);
    names.sort();
    for (const name of names) {
      if (name === 'set-cookie') {
        for (const pair of this[HEADER_LIST]) if (pair[0] === name) combined.push([name, pair[1]]);
      } else {
        combined.push([name, this.get(name)]);
      }
    }
    return combined;
  }
  forEach(callback, thisArg) {
    for (const pair of this._sorted()) callback.call(thisArg, pair[1], pair[0], this);
  }
  keys() {
    return this._sorted().map((pair) => pair[0])[Symbol.iterator]();
  }
  values() {
    return this._sorted().map((pair) => pair[1])[Symbol.iterator]();
  }
  entries() {
    return this._sorted()[Symbol.iterator]();
  }
  [Symbol.iterator]() {
    return this.entries();
  }
}

// ---------------------------------------------------------------------------------------
// Bodies

const BODY = Symbol('body');

function multipartBody(formData) {
  const boundary = '----GustFormBoundary' + randomUuid().replace(/-/g, '');
  let bytes = [];
  const text = (value) => {
    bytes = bytes.concat(utf8Encode(value));
  };
  for (const pair of formData.entries()) {
    const name = pair[0].replace(/\r?\n|\r/g, '%0D%0A').replace(/"/g, '%22');
    text('--' + boundary + '\r\n');
    if (pair[1] instanceof Blob) {
      const filename = (pair[1].name || 'blob').replace(/"/g, '%22');
      text('Content-Disposition: form-data; name="' + name + '"; filename="' + filename + '"\r\n');
      text('Content-Type: ' + (pair[1].type || 'application/octet-stream') + '\r\n\r\n');
      bytes = bytes.concat(Array.from(pair[1][BYTES]));
      text('\r\n');
    } else {
      text('Content-Disposition: form-data; name="' + name + '"\r\n\r\n');
      text(String(pair[1]).replace(/\r?\n|\r/g, '\r\n') + '\r\n');
    }
  }
  text('--' + boundary + '--\r\n');
  return { bytes, type: 'multipart/form-data; boundary=' + boundary };
}

// Converts a BodyInit to { bytes | stream, type }.
function extractBody(init) {
  if (init === null || init === undefined) return null;
  if (typeof init === 'string') return { bytes: utf8Encode(init), type: 'text/plain;charset=UTF-8' };
  if (init instanceof URLSearchParams) {
    return { bytes: utf8Encode(init.toString()), type: 'application/x-www-form-urlencoded;charset=UTF-8' };
  }
  if (init instanceof Blob) return { bytes: Array.from(init[BYTES]), type: init.type || null };
  if (init instanceof FormData) return multipartBody(init);
  if (init instanceof ReadableStream) return { stream: init, type: null };
  const bytes = bytesOf(init);
  if (bytes !== null) return { bytes, type: null };
  return { bytes: utf8Encode(String(init)), type: 'text/plain;charset=UTF-8' };
}

function initBody(target, extracted, headers) {
  const state = { extracted, used: false, stream: null, loader: null };
  Object.defineProperty(target, BODY, { value: state, writable: true });
  if (extracted && extracted.type && headers && !headers.has('content-type')) {
    headers.set('content-type', extracted.type);
  }
}

function takeBytes(target) {
  const state = target[BODY];
  state.used = true;
  if (!state.extracted) return Promise.resolve([]);
  if (state.extracted.stream) return streamBytes(state.extracted.stream);
  if (state.extracted.load) return state.extracted.load();
  return Promise.resolve(state.extracted.bytes);
}

function consumeBody(target) {
  const state = target[BODY];
  if (state.used) return Promise.reject(new TypeError("Failed to execute 'body' on 'Response': body stream already read"));
  if (state.stream && state.stream.locked) return Promise.reject(new TypeError('body stream is locked'));
  return takeBytes(target);
}

const BodyMixin = {
  get body() {
    const state = this[BODY];
    if (!state.extracted) return null;
    if (!state.stream) {
      if (state.extracted.stream) {
        state.stream = state.extracted.stream;
      } else {
        const self = this;
        let done = false;
        state.stream = new ReadableStream({
          pull(controller) {
            if (done) return undefined;
            done = true;
            return takeBytes(self).then((bytes) => {
              if (bytes.length) controller.enqueue(toUint8Array(bytes));
              controller.close();
            });
          },
        });
      }
    }
    return state.stream;
  },
  get bodyUsed() {
    return this[BODY].used;
  },
  arrayBuffer() {
    return consumeBody(this).then((bytes) => toArrayBuffer(bytes));
  },
  bytes() {
    return consumeBody(this).then((bytes) => toUint8Array(bytes));
  },
  blob() {
    const type = this.headers.get('content-type') || '';
    return consumeBody(this).then((bytes) => {
      const blob = new Blob([], { type });
      blob[BYTES] = toUint8Array(bytes);
      return blob;
    });
  },
  text() {
    return consumeBody(this).then((bytes) => utf8Decode(bytes));
  },
  json() {
    return consumeBody(this).then((bytes) => JSON.parse(utf8Decode(bytes)));
  },
  formData() {
    const type = this.headers.get('content-type') || '';
    return consumeBody(this).then((bytes) => {
      const form = new FormData();
      if (/^application\/x-www-form-urlencoded/i.test(type)) {
        for (const pair of parseQueryString(utf8Decode(bytes))) form.append(pair[0], pair[1]);
        return form;
      }
      throw new TypeError('Failed to fetch: could not parse content as FormData.');
    });
  },
};
function mixinBody(proto) {
  for (const key of Object.getOwnPropertyNames(BodyMixin)) {
    Object.defineProperty(proto, key, Object.getOwnPropertyDescriptor(BodyMixin, key));
  }
}

// ---------------------------------------------------------------------------------------
// Request and Response

const STANDARD_METHODS = ['DELETE', 'GET', 'HEAD', 'OPTIONS', 'POST', 'PUT'];
const FORBIDDEN_METHODS = ['CONNECT', 'TRACE', 'TRACK'];

class Request {
  constructor(input, init) {
    init = init || {};
    let source = null;
    if (input instanceof Request) {
      source = input;
      if (input.bodyUsed && init.body === undefined) {
        throw new TypeError("Failed to construct 'Request': Cannot construct a Request with a Request object that has already been used.");
      }
    }
    const url = source ? source.url : resolveUrl(String(input), documentUrl());
    if (url === null) throw new TypeError(`Failed to construct 'Request': Failed to parse URL from ${input}`);
    let method = init.method !== undefined ? String(init.method) : source ? source.method : 'GET';
    const upper = method.toUpperCase();
    if (FORBIDDEN_METHODS.indexOf(upper) >= 0) {
      throw new TypeError(`Failed to construct 'Request': '${method}' HTTP method is unsupported.`);
    }
    if (!/^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/.test(method)) {
      throw new TypeError(`Failed to construct 'Request': '${method}' is not a valid HTTP method.`);
    }
    if (STANDARD_METHODS.indexOf(upper) >= 0) method = upper;
    this.url = url;
    this.method = method;
    this.headers = new Headers(init.headers !== undefined ? init.headers : source ? source.headers : undefined);
    this.mode = init.mode !== undefined ? String(init.mode) : source ? source.mode : 'cors';
    this.credentials = init.credentials !== undefined ? String(init.credentials) : source ? source.credentials : 'same-origin';
    this.cache = init.cache !== undefined ? String(init.cache) : source ? source.cache : 'default';
    this.redirect = init.redirect !== undefined ? String(init.redirect) : source ? source.redirect : 'follow';
    this.referrer = init.referrer !== undefined ? String(init.referrer) : source ? source.referrer : 'about:client';
    this.referrerPolicy = init.referrerPolicy !== undefined ? String(init.referrerPolicy) : source ? source.referrerPolicy : '';
    this.integrity = init.integrity !== undefined ? String(init.integrity) : source ? source.integrity : '';
    this.keepalive = init.keepalive !== undefined ? !!init.keepalive : source ? source.keepalive : false;
    this.destination = '';
    this.duplex = 'half';
    this.signal = init.signal !== undefined && init.signal !== null ? init.signal : source ? source.signal : new AbortSignal(SIGNAL_TOKEN);
    let body = init.body !== undefined && init.body !== null ? extractBody(init.body) : null;
    if (body === null && source && init.body === undefined && source[BODY].extracted) {
      body = source[BODY].extracted;
      source[BODY].used = true;
    }
    if (body && (method === 'GET' || method === 'HEAD')) {
      throw new TypeError("Failed to construct 'Request': Request with GET/HEAD method cannot have body.");
    }
    initBody(this, body, this.headers);
  }
  clone() {
    if (this.bodyUsed) throw new TypeError("Failed to execute 'clone' on 'Request': Request object is already used");
    const copy = new Request(this.url, {
      method: this.method,
      headers: this.headers,
      mode: this.mode,
      credentials: this.credentials,
      cache: this.cache,
      redirect: this.redirect,
      signal: this.signal,
    });
    const state = this[BODY];
    if (state.extracted && state.extracted.bytes) copy[BODY].extracted = state.extracted;
    return copy;
  }
}
mixinBody(Request.prototype);

class Response {
  constructor(body, init) {
    init = init || {};
    const status = init.status !== undefined ? Number(init.status) : 200;
    if (!(status >= 200 && status <= 599) || status !== Math.trunc(status)) {
      throw new RangeError(`Failed to construct 'Response': The status provided (${init.status}) is outside the range [200, 599].`);
    }
    this.type = 'default';
    this.url = '';
    this.redirected = false;
    this.status = status;
    this.statusText = init.statusText !== undefined ? String(init.statusText) : '';
    this.headers = new Headers(init.headers);
    const extracted = body === null || body === undefined ? null : extractBody(body);
    if (extracted && [101, 204, 205, 304].indexOf(status) >= 0) {
      throw new TypeError("Failed to construct 'Response': Response with null body status cannot have body");
    }
    initBody(this, extracted, this.headers);
  }
  get ok() {
    return this.status >= 200 && this.status <= 299;
  }
  clone() {
    if (this.bodyUsed) throw new TypeError("Failed to execute 'clone' on 'Response': Response body is already used");
    const copy = new Response(null, { status: this.status, statusText: this.statusText, headers: this.headers });
    copy.type = this.type;
    copy.url = this.url;
    copy.redirected = this.redirected;
    const state = this[BODY];
    if (state.extracted) {
      if (state.extracted.stream) {
        const parts = state.extracted.stream.tee();
        state.extracted = { stream: parts[0] };
        state.stream = null;
        copy[BODY].extracted = { stream: parts[1] };
      } else if (state.extracted.load) {
        const load = state.extracted.load;
        let cache = null;
        const shared = () => (cache ? cache : (cache = load().then((bytes) => bytes)));
        state.extracted = { load: shared };
        copy[BODY].extracted = { load: shared };
      } else {
        copy[BODY].extracted = state.extracted;
      }
    }
    return copy;
  }
  static error() {
    const response = new Response(null, { status: 200 });
    response.status = 0;
    response.type = 'error';
    return response;
  }
  static redirect(url, status = 302) {
    if ([301, 302, 303, 307, 308].indexOf(status) < 0) throw new RangeError('Invalid status code');
    const response = new Response(null, { status: 200 });
    response.status = status;
    response.headers.set('location', resolveUrl(String(url), documentUrl()));
    return response;
  }
  static json(data, init) {
    const response = new Response(JSON.stringify(data), init);
    if (!response.headers.has('content-type') || response.headers.get('content-type') === 'text/plain;charset=UTF-8') {
      response.headers.set('content-type', 'application/json');
    }
    return response;
  }
}
mixinBody(Response.prototype);

// ---------------------------------------------------------------------------------------
// Transport

let nextRequestId = 1;
const pendingRequests = new Map();

function headerPairs(headers) {
  return headers[HEADER_LIST].map((pair) => [pair[0], pair[1]]);
}

// Starts a network request. `settle` receives { status, statusText, headers, url, error, id }.
function startRequest(options, settle) {
  const id = nextRequestId++;
  pendingRequests.set(id, settle);
  const headers = options.headers
    .map((pair) => pair[0] + ':' + String(pair[1]).replace(/[\u0000\r\n]/g, ' '))
    .join('\n');
  const args = [id, options.method, options.url, headers, options.credentials, options.mode, options.kind];
  try {
    if (options.body && options.body.length) {
      N.netSendBytes(toUint8Array(options.body), ...args);
    } else {
      N.netSend(...args);
    }
  } catch (error) {
    pendingRequests.delete(id);
    throw error;
  }
  return id;
}

function parseHeaderText(text) {
  const out = [];
  if (!text) return out;
  for (const line of text.split('\n')) {
    const colon = line.indexOf(':');
    if (colon > 0) out.push([line.slice(0, colon), line.slice(colon + 1).trim()]);
  }
  return out;
}

N.entry('netDone', function (id, status, statusText, headersText, finalUrl, error) {
  const settle = pendingRequests.get(id);
  if (!settle) return;
  pendingRequests.delete(id);
  settle({
    id,
    status,
    statusText,
    headers: parseHeaderText(headersText),
    url: finalUrl,
    error: error || null,
  });
});
N.entry('netProgress', function (id, loaded, total) {
  const settle = pendingRequests.get(id);
  if (settle && settle.progress) settle.progress(loaded, total);
});

function dataUrlResponse(url) {
  const match = /^data:([^,]*?)(;base64)?,(.*)$/s.exec(url);
  if (!match) return null;
  const type = match[1] || 'text/plain;charset=US-ASCII';
  const bytes = match[2] ? base64Decode(percentDecode(match[3])) : percentDecodeBytes(match[3]);
  if (bytes === null) return null;
  const response = new Response(null, { status: 200, headers: { 'content-type': type } });
  response[BODY].extracted = { bytes };
  response.url = url;
  return response;
}

function once(fn) {
  let called = false;
  let value;
  return () => {
    if (!called) {
      called = true;
      value = fn();
    }
    return value;
  };
}

function fetchImpl(input, init) {
  let request;
  try {
    request = new Request(input, init);
  } catch (error) {
    return Promise.reject(error);
  }
  const signal = request.signal;
  if (signal.aborted) return Promise.reject(signal.reason);
  const url = request.url;
  const scheme = /^([a-z][a-z0-9+.-]*):/i.exec(url);
  const lower = scheme ? scheme[1].toLowerCase() : '';
  if (lower === 'data') {
    const response = dataUrlResponse(url);
    return response ? Promise.resolve(response) : Promise.reject(new TypeError('Failed to fetch'));
  }
  if (lower === 'blob') {
    const blob = blobUrls.get(url);
    if (!blob) return Promise.reject(new TypeError('Failed to fetch'));
    const response = new Response(null, { status: 200, headers: { 'content-type': blob.type, 'content-length': String(blob.size) } });
    response[BODY].extracted = { bytes: Array.from(blob[BYTES]) };
    response.url = url;
    return Promise.resolve(response);
  }
  if (lower !== 'http' && lower !== 'https') return Promise.reject(new TypeError('Failed to fetch'));
  return new Promise((resolve, reject) => {
    const bodyPromise = request[BODY].extracted ? consumeBody(request) : Promise.resolve(null);
    bodyPromise.then((bytes) => {
      if (signal.aborted) {
        reject(signal.reason);
        return;
      }
      let id = 0;
      const settle = (result) => {
        signal.removeEventListener('abort', onAbort);
        if (result.error) {
          reject(new TypeError('Failed to fetch'));
          return;
        }
        const response = new Response(null, { status: 200, statusText: result.statusText });
        response.status = result.status;
        response.headers = new Headers(result.headers);
        response.url = result.url || url;
        response.redirected = !!result.url && result.url !== url;
        response.type = 'basic';
        response[BODY].extracted = [101, 204, 205, 304].indexOf(result.status) >= 0 || request.method === 'HEAD'
          ? null
          : {
              load: once(() => Promise.resolve(netBytes(result.id))),
            };
        resolve(response);
      };
      const onAbort = () => {
        if (pendingRequests.delete(id)) N.netAbort(id);
        reject(signal.reason);
      };
      signal.addEventListener('abort', onAbort);
      try {
        id = startRequest(
          {
            method: request.method,
            url,
            headers: headerPairs(request.headers),
            credentials: request.credentials,
            mode: request.mode,
            redirect: request.redirect,
            cache: request.cache,
            referrer: request.referrer,
            keepalive: request.keepalive,
            body: bytes,
            kind: 'fetch',
          },
          settle,
        );
      } catch (error) {
        signal.removeEventListener('abort', onAbort);
        reject(new TypeError('Failed to fetch'));
      }
    }, reject);
  });
}

// Reads the body of a completed request into a byte array and frees the host's copy.
function netBytes(id) {
  const size = N.netBodySize(id);
  const out = new Array(size);
  let at = 0;
  while (at < size) {
    const chunk = N.netBody(id, at);
    if (!chunk.length) break;
    for (let i = 0; i < chunk.length; i++) out[at + i] = chunk.charCodeAt(i);
    at += chunk.length;
  }
  N.netRelease(id);
  return out;
}

// ---------------------------------------------------------------------------------------
// XMLHttpRequest

class XMLHttpRequestEventTarget extends EventTarget {
  constructor() {
    super();
    this.onloadstart = null;
    this.onprogress = null;
    this.onabort = null;
    this.onerror = null;
    this.onload = null;
    this.ontimeout = null;
    this.onloadend = null;
  }
}
class XMLHttpRequestUpload extends XMLHttpRequestEventTarget {}

const FORBIDDEN_HEADERS = [
  'accept-charset', 'accept-encoding', 'access-control-request-headers', 'access-control-request-method',
  'connection', 'content-length', 'cookie', 'cookie2', 'date', 'dnt', 'expect', 'host', 'keep-alive',
  'origin', 'referer', 'te', 'trailer', 'transfer-encoding', 'upgrade', 'via',
];

class XMLHttpRequest extends XMLHttpRequestEventTarget {
  constructor() {
    super();
    this.readyState = 0;
    this.status = 0;
    this.statusText = '';
    this.responseURL = '';
    this.responseType = '';
    this.timeout = 0;
    this.withCredentials = false;
    this.onreadystatechange = null;
    this.upload = new XMLHttpRequestUpload();
    Object.defineProperty(this, '_s', {
      value: { method: 'GET', url: '', headers: new Headers(), sent: false, id: 0, response: null, headerList: null, bytes: null, mime: null, timer: 0, aborted: false },
    });
  }
  get responseText() {
    if (this.responseType !== '' && this.responseType !== 'text') {
      throw new DOMException("Failed to read the 'responseText' property from 'XMLHttpRequest': The value is only accessible if the object's 'responseType' is '' or 'text' (was '" + this.responseType + "').", 'InvalidStateError');
    }
    return this.readyState < 3 ? '' : this._s.text === undefined ? '' : this._s.text;
  }
  get response() {
    if (this.readyState < 3 || this.readyState === 3 && this.responseType !== '' && this.responseType !== 'text') {
      return this.responseType === '' || this.responseType === 'text' ? '' : null;
    }
    const s = this._s;
    switch (this.responseType) {
      case '':
      case 'text':
        return s.text === undefined ? '' : s.text;
      case 'json':
        if (s.json === undefined) {
          try {
            s.json = s.text === undefined || s.text === '' ? null : JSON.parse(s.text);
          } catch (_) {
            s.json = null;
          }
        }
        return s.json;
      case 'arraybuffer':
        return s.buffer === undefined ? (s.buffer = toArrayBuffer(s.bytes || [])) : s.buffer;
      case 'blob': {
        if (s.blob === undefined) {
          const blob = new Blob([], { type: this.getResponseHeader('content-type') || '' });
          blob[BYTES] = toUint8Array(s.bytes || []);
          s.blob = blob;
        }
        return s.blob;
      }
      case 'document':
        return null;
      default:
        return null;
    }
  }
  get responseXML() {
    if (this.responseType !== '' && this.responseType !== 'document') {
      throw new DOMException("Failed to read the 'responseXML' property from 'XMLHttpRequest': The value is only accessible if the object's 'responseType' is '' or 'document'.", 'InvalidStateError');
    }
    return null;
  }
  _state(value) {
    this.readyState = value;
    this.dispatchEvent(new Event('readystatechange'));
  }
  open(method, url, async, user, password) {
    if (arguments.length < 2) {
      throw new TypeError("Failed to execute 'open' on 'XMLHttpRequest': 2 arguments required, but only " + arguments.length + ' present.');
    }
    if (async === false) {
      throw new DOMException("Failed to execute 'open' on 'XMLHttpRequest': Synchronous requests are not supported.", 'InvalidAccessError');
    }
    method = String(method);
    if (!/^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/.test(method)) {
      throw new DOMException(`Failed to execute 'open' on 'XMLHttpRequest': '${method}' is not a valid HTTP method.`, 'SyntaxError');
    }
    if (FORBIDDEN_METHODS.indexOf(method.toUpperCase()) >= 0) {
      throw new DOMException(`Failed to execute 'open' on 'XMLHttpRequest': '${method}' HTTP method is unsupported.`, 'SecurityError');
    }
    const resolved = resolveUrl(String(url), documentUrl());
    if (resolved === null) throw new DOMException(`Failed to execute 'open' on 'XMLHttpRequest': Invalid URL`, 'SyntaxError');
    this._abortActive(true);
    const s = this._s;
    s.method = STANDARD_METHODS.indexOf(method.toUpperCase()) >= 0 ? method.toUpperCase() : method;
    s.url = resolved;
    s.headers = new Headers();
    s.sent = false;
    s.response = null;
    s.text = undefined;
    s.json = undefined;
    s.buffer = undefined;
    s.blob = undefined;
    s.bytes = null;
    s.headerList = null;
    s.aborted = false;
    this.status = 0;
    this.statusText = '';
    this.responseURL = '';
    this._state(1);
  }
  setRequestHeader(name, value) {
    if (this.readyState !== 1 || this._s.sent) {
      throw new DOMException("Failed to execute 'setRequestHeader' on 'XMLHttpRequest': The object's state must be OPENED.", 'InvalidStateError');
    }
    const lower = normalizeHeaderName(name);
    if (FORBIDDEN_HEADERS.indexOf(lower) >= 0 || /^(proxy-|sec-)/.test(lower)) return;
    this._s.headers.append(lower, value);
  }
  overrideMimeType(mime) {
    this._s.mime = String(mime);
  }
  getResponseHeader(name) {
    const list = this._s.headerList;
    if (this.readyState < 2 || !list) return null;
    return list.get(name);
  }
  getAllResponseHeaders() {
    const list = this._s.headerList;
    if (this.readyState < 2 || !list) return '';
    return list
      ._sorted()
      .map((pair) => pair[0] + ': ' + pair[1] + '\r\n')
      .join('');
  }
  send(body) {
    const s = this._s;
    if (this.readyState !== 1 || s.sent) {
      throw new DOMException("Failed to execute 'send' on 'XMLHttpRequest': The object's state must be OPENED.", 'InvalidStateError');
    }
    let bytes = null;
    if (body !== null && body !== undefined && s.method !== 'GET' && s.method !== 'HEAD') {
      const extracted = extractBody(body);
      if (extracted.stream) throw new TypeError('ReadableStream request bodies are not supported');
      bytes = extracted.bytes;
      if (extracted.type && !s.headers.has('content-type')) s.headers.set('content-type', extracted.type);
    }
    s.sent = true;
    this.dispatchEvent(new ProgressEvent('loadstart'));
    if (bytes && bytes.length) {
      this.upload.dispatchEvent(new ProgressEvent('loadstart', { lengthComputable: true, loaded: 0, total: bytes.length }));
    }
    const xhr = this;
    const settle = (result) => {
      if (s.aborted) return;
      if (s.timer) hostClearTimeout(s.timer);
      s.timer = 0;
      s.id = 0;
      if (result.error) {
        xhr._fail('error');
        return;
      }
      s.headerList = new Headers(result.headers);
      xhr.status = result.status;
      xhr.statusText = result.statusText || '';
      xhr.responseURL = result.url || s.url;
      xhr._state(2);
      if (s.aborted) return;
      const mime = s.mime || s.headerList.get('content-type') || '';
      const raw = netBytes(result.id);
      s.bytes = raw;
      if (xhr.responseType === '' || xhr.responseType === 'text' || xhr.responseType === 'json') {
        const charset = /charset=([^;]+)/i.exec(mime);
        s.text = charset && /^(iso-8859-1|latin1|windows-1252)$/i.test(charset[1].trim()) ? raw.map((b) => String.fromCharCode(b)).join('') : utf8Decode(raw);
      }
      xhr._state(3);
      if (s.aborted) return;
      xhr.dispatchEvent(new ProgressEvent('progress', { lengthComputable: true, loaded: raw.length, total: raw.length }));
      if (s.aborted) return;
      xhr._state(4);
      if (s.aborted) return;
      xhr.dispatchEvent(new ProgressEvent('load', { lengthComputable: true, loaded: raw.length, total: raw.length }));
      xhr.dispatchEvent(new ProgressEvent('loadend', { lengthComputable: true, loaded: raw.length, total: raw.length }));
    };
    settle.progress = (loaded, total) => {
      if (!s.aborted && xhr.readyState >= 1) {
        xhr.dispatchEvent(new ProgressEvent('progress', { lengthComputable: total > 0, loaded, total }));
      }
    };
    try {
      s.id = startRequest(
        {
          method: s.method,
          url: s.url,
          headers: headerPairs(s.headers),
          credentials: this.withCredentials ? 'include' : 'same-origin',
          mode: 'cors',
          redirect: 'follow',
          cache: 'default',
          referrer: 'about:client',
          body: bytes,
          kind: 'xhr',
        },
        settle,
      );
    } catch (error) {
      hostSetTimeout(() => this._fail('error'), 0);
      return;
    }
    if (this.timeout > 0) {
      s.timer = hostSetTimeout(() => {
        s.timer = 0;
        if (s.id && pendingRequests.delete(s.id)) N.netAbort(s.id);
        s.id = 0;
        xhr._fail('timeout');
      }, this.timeout);
    }
  }
  _fail(type) {
    const s = this._s;
    s.sent = false;
    this.status = 0;
    this.statusText = '';
    if (this.readyState !== 4) this._state(4);
    this.dispatchEvent(new ProgressEvent(type));
    this.dispatchEvent(new ProgressEvent('loadend'));
  }
  _abortActive(silent) {
    const s = this._s;
    if (s.id) {
      if (pendingRequests.delete(s.id)) N.netAbort(s.id);
      s.id = 0;
    }
    if (s.timer) hostClearTimeout(s.timer);
    s.timer = 0;
    s.aborted = true;
  }
  abort() {
    const s = this._s;
    const active = s.sent && this.readyState !== 4 && this.readyState !== 0;
    this._abortActive(false);
    if (active) {
      s.sent = false;
      this.readyState = 4;
      this.dispatchEvent(new Event('readystatechange'));
      this.dispatchEvent(new ProgressEvent('abort'));
      this.dispatchEvent(new ProgressEvent('loadend'));
    }
    this.readyState = this.readyState === 4 ? 0 : this.readyState;
    this.status = 0;
    this.statusText = '';
  }
}
for (const [name, value] of [['UNSENT', 0], ['OPENED', 1], ['HEADERS_RECEIVED', 2], ['LOADING', 3], ['DONE', 4]]) {
  Object.defineProperty(XMLHttpRequest, name, { value });
  Object.defineProperty(XMLHttpRequest.prototype, name, { value });
}

// ---------------------------------------------------------------------------------------
// Beacon and event source

function sendBeacon(url, data) {
  try {
    fetchImpl(url, { method: 'POST', body: data === undefined ? null : data, keepalive: true, mode: 'no-cors', credentials: 'include' }).catch(() => {});
    return true;
  } catch (_) {
    return false;
  }
}

class EventSource extends EventTarget {
  constructor(url, init) {
    super();
    this.url = resolveUrl(String(url), documentUrl()) || String(url);
    this.withCredentials = !!(init && init.withCredentials);
    this.readyState = 0;
    this.onopen = null;
    this.onmessage = null;
    this.onerror = null;
    hostSetTimeout(() => {
      if (this.readyState === 2) return;
      this.readyState = 2;
      this.dispatchEvent(new Event('error'));
    }, 0);
  }
  close() {
    this.readyState = 2;
  }
}
for (const [name, value] of [['CONNECTING', 0], ['OPEN', 1], ['CLOSED', 2]]) {
  Object.defineProperty(EventSource, name, { value });
  Object.defineProperty(EventSource.prototype, name, { value });
}

publishAll({
  ReadableStream,
  ReadableStreamDefaultReader,
  ReadableStreamDefaultController,
  WritableStream,
  WritableStreamDefaultWriter,
  TransformStream,
  TextDecoderStream,
  TextEncoderStream,
  Headers,
  Request,
  Response,
  fetch: fetchImpl,
  XMLHttpRequest,
  XMLHttpRequestEventTarget,
  XMLHttpRequestUpload,
  EventSource,
});
