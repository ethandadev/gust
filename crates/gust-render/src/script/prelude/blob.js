// Gust page library, part 4: Blob, File, FileReader, FormData, crypto.

const BYTES = Symbol('blobBytes');

function partBytes(part) {
  if (typeof part === 'string') return utf8Encode(part);
  if (part instanceof Blob) return Array.from(part[BYTES]);
  const bytes = bytesOf(part);
  if (bytes !== null) return bytes;
  return utf8Encode(String(part));
}

class Blob {
  constructor(parts, options) {
    let bytes = [];
    if (parts !== undefined && parts !== null) {
      if (!isObjectLike(parts) || typeof parts[Symbol.iterator] !== 'function') {
        throw new TypeError("Failed to construct 'Blob': The provided value cannot be converted to a sequence.");
      }
      for (const part of parts) bytes = bytes.concat(partBytes(part));
    }
    Object.defineProperty(this, BYTES, { value: toUint8Array(bytes), writable: true });
    const type = options && options.type !== undefined ? String(options.type) : '';
    this.type = /[^ -~]/.test(type) ? '' : type.toLowerCase();
  }
  get size() {
    return this[BYTES].length;
  }
  slice(start, end, contentType) {
    const size = this.size;
    let from = start === undefined ? 0 : Math.trunc(toNumber(start, 0));
    let to = end === undefined ? size : Math.trunc(toNumber(end, 0));
    from = from < 0 ? Math.max(size + from, 0) : Math.min(from, size);
    to = to < 0 ? Math.max(size + to, 0) : Math.min(to, size);
    const bytes = Array.from(this[BYTES]).slice(from, Math.max(from, to));
    const blob = new Blob([], { type: contentType === undefined ? '' : contentType });
    blob[BYTES] = toUint8Array(bytes);
    return blob;
  }
  text() {
    return Promise.resolve(utf8Decode(this[BYTES]));
  }
  arrayBuffer() {
    return Promise.resolve(toArrayBuffer(Array.from(this[BYTES])));
  }
  bytes() {
    return Promise.resolve(toUint8Array(Array.from(this[BYTES])));
  }
  stream() {
    const bytes = this[BYTES];
    return new ReadableStream({
      start(controller) {
        if (bytes.length) controller.enqueue(toUint8Array(Array.from(bytes)));
        controller.close();
      },
    });
  }
}

class File extends Blob {
  constructor(parts, name, options) {
    if (arguments.length < 2) {
      throw new TypeError("Failed to construct 'File': 2 arguments required, but only " + arguments.length + ' present.');
    }
    super(parts, options);
    this.name = String(name);
    this.lastModified = options && options.lastModified !== undefined ? Number(options.lastModified) : Date.now();
    this.webkitRelativePath = '';
  }
}

class FileReader extends EventTarget {
  constructor() {
    super();
    this.readyState = 0;
    this.result = null;
    this.error = null;
    this.onloadstart = null;
    this.onprogress = null;
    this.onload = null;
    this.onabort = null;
    this.onerror = null;
    this.onloadend = null;
    Object.defineProperty(this, '_token', { value: 0, writable: true });
  }
  _read(blob, convert) {
    if (!(blob instanceof Blob)) {
      throw new TypeError("Failed to execute 'read' on 'FileReader': parameter 1 is not of type 'Blob'.");
    }
    if (this.readyState === 1) throw new DOMException('The object is in an invalid state.', 'InvalidStateError');
    this.readyState = 1;
    this.result = null;
    const token = ++this._token;
    hostSetTimeout(() => {
      if (this._token !== token) return;
      this.dispatchEvent(new ProgressEvent('loadstart', { lengthComputable: true, loaded: 0, total: blob.size }));
      if (this._token !== token) return;
      this.result = convert(blob[BYTES]);
      this.readyState = 2;
      this.dispatchEvent(new ProgressEvent('progress', { lengthComputable: true, loaded: blob.size, total: blob.size }));
      this.dispatchEvent(new ProgressEvent('load', { lengthComputable: true, loaded: blob.size, total: blob.size }));
      this.dispatchEvent(new ProgressEvent('loadend', { lengthComputable: true, loaded: blob.size, total: blob.size }));
    }, 0);
  }
  readAsArrayBuffer(blob) {
    this._read(blob, (bytes) => toArrayBuffer(Array.from(bytes)));
  }
  readAsText(blob) {
    this._read(blob, (bytes) => utf8Decode(bytes));
  }
  readAsBinaryString(blob) {
    this._read(blob, (bytes) => {
      let out = '';
      for (let i = 0; i < bytes.length; i++) out += String.fromCharCode(bytes[i]);
      return out;
    });
  }
  readAsDataURL(blob) {
    this._read(blob, (bytes) => 'data:' + (blob.type || 'application/octet-stream') + ';base64,' + base64Encode(bytes));
  }
  abort() {
    if (this.readyState !== 1) return;
    this._token++;
    this.readyState = 2;
    this.result = null;
    this.dispatchEvent(new ProgressEvent('abort'));
    this.dispatchEvent(new ProgressEvent('loadend'));
  }
}
Object.defineProperty(FileReader, 'EMPTY', { value: 0 });
Object.defineProperty(FileReader, 'LOADING', { value: 1 });
Object.defineProperty(FileReader, 'DONE', { value: 2 });

const FORM_ENTRIES = Symbol('formEntries');

function formValue(value, filename) {
  if (value instanceof Blob) {
    if (value instanceof File && filename === undefined) return value;
    const file = new File([value], filename === undefined ? (value instanceof File ? value.name : 'blob') : String(filename), {
      type: value.type,
    });
    return file;
  }
  return String(value);
}

class FormData {
  constructor(form) {
    Object.defineProperty(this, FORM_ENTRIES, { value: [], writable: true });
    if (form !== undefined && form !== null) {
      if (!form || form.nodeType !== 1 || String(form.tagName).toLowerCase() !== 'form') {
        throw new TypeError("Failed to construct 'FormData': parameter 1 is not of type 'HTMLFormElement'.");
      }
      const controls = form.querySelectorAll('input,select,textarea');
      for (let i = 0; i < controls.length; i++) {
        const control = controls[i];
        const name = control.getAttribute('name');
        if (!name || control.hasAttribute('disabled')) continue;
        const tag = String(control.tagName).toLowerCase();
        const type = (control.getAttribute('type') || 'text').toLowerCase();
        if (tag === 'input') {
          if (type === 'file' || type === 'submit' || type === 'button' || type === 'reset' || type === 'image') continue;
          if ((type === 'checkbox' || type === 'radio') && !control.hasAttribute('checked')) continue;
          this[FORM_ENTRIES].push([name, String(control.value === undefined || control.value === '' && (type === 'checkbox' || type === 'radio') ? 'on' : control.value)]);
        } else if (tag === 'textarea') {
          this[FORM_ENTRIES].push([name, String(control.value === undefined ? control.textContent : control.value)]);
        } else {
          const options = control.querySelectorAll('option');
          for (let j = 0; j < options.length; j++) {
            if (options[j].hasAttribute('selected')) {
              this[FORM_ENTRIES].push([name, options[j].getAttribute('value') || options[j].textContent]);
            }
          }
        }
      }
    }
  }
  append(name, value, filename) {
    this[FORM_ENTRIES].push([String(name), formValue(value, filename)]);
  }
  delete(name) {
    name = String(name);
    this[FORM_ENTRIES] = this[FORM_ENTRIES].filter((entry) => entry[0] !== name);
  }
  get(name) {
    name = String(name);
    for (const entry of this[FORM_ENTRIES]) if (entry[0] === name) return entry[1];
    return null;
  }
  getAll(name) {
    name = String(name);
    return this[FORM_ENTRIES].filter((entry) => entry[0] === name).map((entry) => entry[1]);
  }
  has(name) {
    name = String(name);
    return this[FORM_ENTRIES].some((entry) => entry[0] === name);
  }
  set(name, value, filename) {
    name = String(name);
    const replacement = [name, formValue(value, filename)];
    let placed = false;
    const next = [];
    for (const entry of this[FORM_ENTRIES]) {
      if (entry[0] === name) {
        if (!placed) {
          placed = true;
          next.push(replacement);
        }
      } else {
        next.push(entry);
      }
    }
    if (!placed) next.push(replacement);
    this[FORM_ENTRIES] = next;
  }
  forEach(callback, thisArg) {
    for (const entry of this[FORM_ENTRIES].slice()) callback.call(thisArg, entry[1], entry[0], this);
  }
  keys() {
    return this[FORM_ENTRIES].map((entry) => entry[0])[Symbol.iterator]();
  }
  values() {
    return this[FORM_ENTRIES].map((entry) => entry[1])[Symbol.iterator]();
  }
  entries() {
    return this[FORM_ENTRIES].map((entry) => [entry[0], entry[1]])[Symbol.iterator]();
  }
  [Symbol.iterator]() {
    return this.entries();
  }
}

// ---------------------------------------------------------------------------------------
// crypto

function randomBytes(count) {
  const hex = N.randomHex(count);
  const out = new Array(count);
  for (let i = 0; i < count; i++) out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return out;
}
function randomUuid() {
  const b = randomBytes(16);
  b[6] = (b[6] & 15) | 64;
  b[8] = (b[8] & 63) | 128;
  const h = b.map((v) => (v < 16 ? '0' : '') + v.toString(16));
  return h.slice(0, 4).join('') + '-' + h.slice(4, 6).join('') + '-' + h.slice(6, 8).join('') + '-' + h.slice(8, 10).join('') + '-' + h.slice(10).join('');
}

function rotl(value, bits) {
  return ((value << bits) | (value >>> (32 - bits))) >>> 0;
}
function rotr(value, bits) {
  return ((value >>> bits) | (value << (32 - bits))) >>> 0;
}
function padMessage(bytes) {
  const out = bytes.slice();
  out.push(0x80);
  while (out.length % 64 !== 56) out.push(0);
  const bits = bytes.length * 8;
  const high = Math.floor(bits / 4294967296);
  const low = bits >>> 0;
  out.push((high >>> 24) & 255, (high >>> 16) & 255, (high >>> 8) & 255, high & 255);
  out.push((low >>> 24) & 255, (low >>> 16) & 255, (low >>> 8) & 255, low & 255);
  return out;
}
function wordsToBytes(words) {
  const out = [];
  for (const word of words) out.push((word >>> 24) & 255, (word >>> 16) & 255, (word >>> 8) & 255, word & 255);
  return out;
}
function sha1(bytes) {
  const message = padMessage(bytes);
  let h0 = 0x67452301, h1 = 0xefcdab89, h2 = 0x98badcfe, h3 = 0x10325476, h4 = 0xc3d2e1f0;
  const w = new Array(80);
  for (let offset = 0; offset < message.length; offset += 64) {
    for (let i = 0; i < 16; i++) {
      const j = offset + i * 4;
      w[i] = ((message[j] << 24) | (message[j + 1] << 16) | (message[j + 2] << 8) | message[j + 3]) >>> 0;
    }
    for (let i = 16; i < 80; i++) w[i] = rotl(w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16], 1);
    let a = h0, b = h1, c = h2, d = h3, e = h4;
    for (let i = 0; i < 80; i++) {
      let f, k;
      if (i < 20) { f = (b & c) | (~b & d); k = 0x5a827999; }
      else if (i < 40) { f = b ^ c ^ d; k = 0x6ed9eba1; }
      else if (i < 60) { f = (b & c) | (b & d) | (c & d); k = 0x8f1bbcdc; }
      else { f = b ^ c ^ d; k = 0xca62c1d6; }
      const temp = (rotl(a, 5) + (f >>> 0) + e + k + w[i]) >>> 0;
      e = d; d = c; c = rotl(b, 30); b = a; a = temp;
    }
    h0 = (h0 + a) >>> 0; h1 = (h1 + b) >>> 0; h2 = (h2 + c) >>> 0; h3 = (h3 + d) >>> 0; h4 = (h4 + e) >>> 0;
  }
  return wordsToBytes([h0, h1, h2, h3, h4]);
}
const SHA256_K = [
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];
function sha256(bytes) {
  const message = padMessage(bytes);
  const h = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
  const w = new Array(64);
  for (let offset = 0; offset < message.length; offset += 64) {
    for (let i = 0; i < 16; i++) {
      const j = offset + i * 4;
      w[i] = ((message[j] << 24) | (message[j + 1] << 16) | (message[j + 2] << 8) | message[j + 3]) >>> 0;
    }
    for (let i = 16; i < 64; i++) {
      const s0 = rotr(w[i - 15], 7) ^ rotr(w[i - 15], 18) ^ (w[i - 15] >>> 3);
      const s1 = rotr(w[i - 2], 17) ^ rotr(w[i - 2], 19) ^ (w[i - 2] >>> 10);
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
    }
    let [a, b, c, d, e, f, g, hh] = h;
    for (let i = 0; i < 64; i++) {
      const s1 = rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25);
      const ch = (e & f) ^ (~e & g);
      const t1 = (hh + s1 + ch + SHA256_K[i] + w[i]) >>> 0;
      const s0 = rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22);
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const t2 = (s0 + maj) >>> 0;
      hh = g; g = f; f = e; e = (d + t1) >>> 0; d = c; c = b; b = a; a = (t1 + t2) >>> 0;
    }
    h[0] = (h[0] + a) >>> 0; h[1] = (h[1] + b) >>> 0; h[2] = (h[2] + c) >>> 0; h[3] = (h[3] + d) >>> 0;
    h[4] = (h[4] + e) >>> 0; h[5] = (h[5] + f) >>> 0; h[6] = (h[6] + g) >>> 0; h[7] = (h[7] + hh) >>> 0;
  }
  return wordsToBytes(h);
}

class CryptoKey {
  constructor() {
    throw new TypeError('Illegal constructor');
  }
}
class SubtleCrypto {
  digest(algorithm, data) {
    const name = String(isObjectLike(algorithm) ? algorithm.name : algorithm).toUpperCase();
    const bytes = bytesOf(data);
    if (bytes === null) {
      return Promise.reject(new TypeError("Failed to execute 'digest' on 'SubtleCrypto': 2nd argument is not of type '(ArrayBuffer or ArrayBufferView)'."));
    }
    if (name === 'SHA-1') return Promise.resolve(toArrayBuffer(sha1(bytes)));
    if (name === 'SHA-256') return Promise.resolve(toArrayBuffer(sha256(bytes)));
    return Promise.reject(new DOMException('Unrecognized name.', 'NotSupportedError'));
  }
}
for (const method of ['generateKey', 'importKey', 'exportKey', 'sign', 'verify', 'encrypt', 'decrypt', 'deriveBits', 'deriveKey', 'wrapKey', 'unwrapKey']) {
  SubtleCrypto.prototype[method] = function () {
    return Promise.reject(new DOMException('The operation is not supported.', 'NotSupportedError'));
  };
}
const subtle = Object.create(SubtleCrypto.prototype);

function isFloatArray(array) {
  for (const name of ['Float32Array', 'Float64Array']) {
    const Ctor = global[name];
    try {
      if (typeof Ctor === 'function' && Ctor.prototype && array instanceof Ctor) return true;
    } catch (_) {}
  }
  return false;
}

class Crypto {
  constructor() {
    throw new TypeError('Illegal constructor');
  }
  getRandomValues(array) {
    const size = array && array.buffer ? array.BYTES_PER_ELEMENT || (array.length ? array.byteLength / array.length : 1) : 0;
    if (!size || isFloatArray(array)) {
      throw new DOMException("The provided ArrayBufferView is not an integer array type.", 'TypeMismatchError');
    }
    if (array.length * size > 65536) {
      throw new DOMException('The ArrayBufferView\'s byte length (' + array.length * size + ') exceeds the number of bytes of entropy available via this API (65536).', 'QuotaExceededError');
    }
    const bytes = randomBytes(array.length * size);
    for (let i = 0; i < array.length; i++) {
      let value = 0;
      for (let k = size - 1; k >= 0; k--) value = value * 256 + bytes[i * size + k];
      array[i] = value;
    }
    return array;
  }
  randomUUID() {
    return randomUuid();
  }
}
const cryptoObject = Object.create(Crypto.prototype);
Object.defineProperty(cryptoObject, 'subtle', { value: subtle, enumerable: true });

publishAll({ Blob, File, FileReader, FormData, Crypto, SubtleCrypto, CryptoKey, crypto: cryptoObject });
