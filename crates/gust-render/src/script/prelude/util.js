// Gust page library, part 2: byte, UTF-8 and base64 helpers, TextEncoder/TextDecoder,
// atob/btoa. Later parts (URL, Blob, fetch, crypto) build on these.

// ---------------------------------------------------------------------------------------
// Typed array compatibility. The engine's typed arrays are minimal; fill in what pages use
// without replacing anything the engine already provides. `subarray` copies instead of
// aliasing the underlying buffer.

const TYPED_ARRAYS = [
  ['Int8Array', 1], ['Uint8Array', 1], ['Uint8ClampedArray', 1], ['Int16Array', 2], ['Uint16Array', 2],
  ['Int32Array', 4], ['Uint32Array', 4], ['Float32Array', 4], ['Float64Array', 8],
];
function compatDefine(target, name, value) {
  if (target[name] === undefined) {
    Object.defineProperty(target, name, { value, writable: true, configurable: true, enumerable: false });
  }
}
for (const [name, size] of TYPED_ARRAYS) {
  const Ctor = global[name];
  if (typeof Ctor !== 'function' || !Ctor.prototype) continue;
  compatDefine(Ctor, 'BYTES_PER_ELEMENT', size);
  compatDefine(Ctor.prototype, 'BYTES_PER_ELEMENT', size);
  const proto = Ctor.prototype;
  const clampIndex = (value, length, fallback) => {
    if (value === undefined) return fallback;
    value = Math.trunc(Number(value)) || 0;
    return value < 0 ? Math.max(length + value, 0) : Math.min(value, length);
  };
  compatDefine(proto, 'slice', function slice(start, end) {
    const from = clampIndex(start, this.length, 0);
    const to = clampIndex(end, this.length, this.length);
    const out = new Ctor(Math.max(to - from, 0));
    for (let i = from; i < to; i++) out[i - from] = this[i];
    return out;
  });
  compatDefine(proto, 'subarray', proto.slice);
  compatDefine(proto, 'set', function set(source, offset) {
    offset = offset === undefined ? 0 : Number(offset);
    if (offset < 0 || offset + source.length > this.length) throw new RangeError('offset is out of bounds');
    for (let i = 0; i < source.length; i++) this[offset + i] = source[i];
  });
  compatDefine(proto, 'fill', function fill(value, start, end) {
    const from = clampIndex(start, this.length, 0);
    const to = clampIndex(end, this.length, this.length);
    for (let i = from; i < to; i++) this[i] = value;
    return this;
  });
  compatDefine(proto, 'indexOf', function indexOf(value, from) {
    for (let i = clampIndex(from, this.length, 0); i < this.length; i++) if (this[i] === value) return i;
    return -1;
  });
}
if (typeof ArrayBuffer === 'function' && ArrayBuffer.prototype) {
  compatDefine(ArrayBuffer.prototype, 'slice', function slice(start, end) {
    const view = new Uint8Array(this);
    const copy = view.slice(start, end);
    return copy.buffer;
  });
}

function utf8Encode(text) {
  const out = [];
  text = String(text);
  for (let i = 0; i < text.length; i++) {
    let code = text.charCodeAt(i);
    if (code >= 0xd800 && code <= 0xdbff && i + 1 < text.length) {
      const next = text.charCodeAt(i + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        code = 0x10000 + ((code - 0xd800) << 10) + (next - 0xdc00);
        i++;
      } else {
        code = 0xfffd;
      }
    } else if (code >= 0xd800 && code <= 0xdfff) {
      code = 0xfffd;
    }
    if (code < 0x80) {
      out.push(code);
    } else if (code < 0x800) {
      out.push(0xc0 | (code >> 6), 0x80 | (code & 63));
    } else if (code < 0x10000) {
      out.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));
    } else {
      out.push(
        0xf0 | (code >> 18),
        0x80 | ((code >> 12) & 63),
        0x80 | ((code >> 6) & 63),
        0x80 | (code & 63),
      );
    }
  }
  return out;
}

function codePointString(code) {
  if (code < 0x10000) return String.fromCharCode(code);
  code -= 0x10000;
  return String.fromCharCode(0xd800 + (code >> 10), 0xdc00 + (code & 1023));
}

// Decodes UTF-8 from any indexable byte sequence; invalid sequences become U+FFFD.
function utf8Decode(bytes, start, end) {
  start = start === undefined ? 0 : start;
  end = end === undefined ? bytes.length : end;
  let out = '';
  let chunk = [];
  const flush = () => {
    if (chunk.length) {
      out += String.fromCharCode.apply(null, chunk);
      chunk = [];
    }
  };
  let i = start;
  while (i < end) {
    const b = bytes[i];
    let code = 0xfffd;
    let length = 1;
    if (b < 0x80) {
      code = b;
    } else if (b >= 0xc2 && b <= 0xdf && i + 1 < end && (bytes[i + 1] & 0xc0) === 0x80) {
      code = ((b & 31) << 6) | (bytes[i + 1] & 63);
      length = 2;
    } else if (b >= 0xe0 && b <= 0xef && i + 2 < end && (bytes[i + 1] & 0xc0) === 0x80 && (bytes[i + 2] & 0xc0) === 0x80) {
      const value = ((b & 15) << 12) | ((bytes[i + 1] & 63) << 6) | (bytes[i + 2] & 63);
      if (value >= 0x800 && !(value >= 0xd800 && value <= 0xdfff)) {
        code = value;
        length = 3;
      }
    } else if (b >= 0xf0 && b <= 0xf4 && i + 3 < end && (bytes[i + 1] & 0xc0) === 0x80 && (bytes[i + 2] & 0xc0) === 0x80 && (bytes[i + 3] & 0xc0) === 0x80) {
      const value = ((b & 7) << 18) | ((bytes[i + 1] & 63) << 12) | ((bytes[i + 2] & 63) << 6) | (bytes[i + 3] & 63);
      if (value >= 0x10000 && value <= 0x10ffff) {
        code = value;
        length = 4;
      }
    }
    i += length;
    if (code < 0x10000) {
      chunk.push(code);
    } else {
      const reduced = code - 0x10000;
      chunk.push(0xd800 + (reduced >> 10), 0xdc00 + (reduced & 1023));
    }
    if (chunk.length >= 4096) flush();
  }
  flush();
  return out;
}

const BASE64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';

function base64Encode(bytes) {
  let out = '';
  const length = bytes.length;
  for (let i = 0; i < length; i += 3) {
    const a = bytes[i];
    const b = i + 1 < length ? bytes[i + 1] : 0;
    const c = i + 2 < length ? bytes[i + 2] : 0;
    out += BASE64[a >> 2] + BASE64[((a & 3) << 4) | (b >> 4)];
    out += i + 1 < length ? BASE64[((b & 15) << 2) | (c >> 6)] : '=';
    out += i + 2 < length ? BASE64[c & 63] : '=';
  }
  return out;
}

// Returns an array of bytes, or null when the text is not valid base64.
function base64Decode(text) {
  text = String(text).replace(/[\t\n\f\r ]+/g, '');
  if (text.length % 4 === 0) text = text.replace(/==?$/, '');
  if (text.length % 4 === 1 || /[^A-Za-z0-9+/]/.test(text)) return null;
  const out = [];
  let buffer = 0;
  let bits = 0;
  for (let i = 0; i < text.length; i++) {
    buffer = (buffer << 6) | BASE64.indexOf(text[i]);
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      out.push((buffer >> bits) & 255);
      buffer &= (1 << bits) - 1;
    }
  }
  return out;
}

function atob(data) {
  if (arguments.length === 0) {
    throw new TypeError("Failed to execute 'atob' on 'Window': 1 argument required, but only 0 present.");
  }
  const bytes = base64Decode(data);
  if (bytes === null) {
    throw new DOMException('The string to be decoded is not correctly encoded.', 'InvalidCharacterError');
  }
  let out = '';
  for (let i = 0; i < bytes.length; i++) out += String.fromCharCode(bytes[i]);
  return out;
}

function btoa(data) {
  if (arguments.length === 0) {
    throw new TypeError("Failed to execute 'btoa' on 'Window': 1 argument required, but only 0 present.");
  }
  data = String(data);
  const bytes = [];
  for (let i = 0; i < data.length; i++) {
    const code = data.charCodeAt(i);
    if (code > 255) {
      throw new DOMException('The string to be encoded contains characters outside of the Latin1 range.', 'InvalidCharacterError');
    }
    bytes.push(code);
  }
  return base64Encode(bytes);
}

// Reads the bytes of an ArrayBuffer or a typed array view as a plain array.
function bytesOf(source) {
  if (source instanceof ArrayBuffer) return Array.from(new Uint8Array(source));
  if (source && source.buffer instanceof ArrayBuffer) {
    const view = new Uint8Array(source.buffer, source.byteOffset || 0, source.byteLength);
    return Array.from(view);
  }
  return null;
}

function toUint8Array(bytes) {
  const out = new Uint8Array(bytes.length);
  for (let i = 0; i < bytes.length; i++) out[i] = bytes[i];
  return out;
}
function toArrayBuffer(bytes) {
  return toUint8Array(bytes).buffer;
}

class TextEncoder {
  constructor() {
    this.encoding = 'utf-8';
  }
  encode(input) {
    return toUint8Array(utf8Encode(input === undefined ? '' : input));
  }
  encodeInto(source, destination) {
    const bytes = utf8Encode(source);
    let written = 0;
    let read = 0;
    let index = 0;
    const text = String(source);
    while (index < text.length) {
      const code = text.codePointAt(index);
      const width = code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
      if (written + width > destination.length) break;
      for (let k = 0; k < width; k++) destination[written + k] = bytes[written + k];
      written += width;
      index += code > 0xffff ? 2 : 1;
      read = index;
    }
    return { read, written };
  }
}

const LABELS = {
  'utf-8': 'utf-8',
  utf8: 'utf-8',
  'unicode-1-1-utf-8': 'utf-8',
  'utf-16le': 'utf-16le',
  'utf-16': 'utf-16le',
  ucs2: 'utf-16le',
  'ucs-2': 'utf-16le',
  'utf-16be': 'utf-16be',
  'iso-8859-1': 'windows-1252',
  latin1: 'windows-1252',
  ascii: 'windows-1252',
  'us-ascii': 'windows-1252',
  'windows-1252': 'windows-1252',
};

class TextDecoder {
  constructor(label = 'utf-8', options = {}) {
    const encoding = LABELS[String(label).trim().toLowerCase()];
    if (!encoding) {
      throw new RangeError(`Failed to construct 'TextDecoder': The encoding label provided ('${label}') is invalid.`);
    }
    this.encoding = encoding;
    this.fatal = !!options.fatal;
    this.ignoreBOM = !!options.ignoreBOM;
    this._pending = [];
  }
  decode(input, options) {
    let bytes = input === undefined ? [] : bytesOf(input);
    if (bytes === null) throw new TypeError("Failed to execute 'decode' on 'TextDecoder': The provided value is not of type '(ArrayBuffer or ArrayBufferView)'.");
    const stream = !!(options && options.stream);
    if (this._pending.length) {
      bytes = this._pending.concat(bytes);
      this._pending = [];
    }
    let text;
    if (this.encoding === 'utf-8') {
      let end = bytes.length;
      if (stream) {
        // Hold back an incomplete trailing sequence until the next chunk.
        let back = 0;
        while (back < 3 && end - back > 0 && (bytes[end - back - 1] & 0xc0) === 0x80) back++;
        const lead = end - back - 1;
        if (lead >= 0) {
          const b = bytes[lead];
          const need = b >= 0xf0 ? 4 : b >= 0xe0 ? 3 : b >= 0xc0 ? 2 : 1;
          if (need > back + 1) end = lead;
        }
        this._pending = bytes.slice(end);
      }
      let start = 0;
      if (!this.ignoreBOM && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) start = 3;
      text = utf8Decode(bytes, start, end);
      if (this.fatal && text.indexOf('�') >= 0) {
        throw new TypeError("Failed to execute 'decode' on 'TextDecoder': The encoded data was not valid for encoding utf-8");
      }
    } else if (this.encoding === 'utf-16le' || this.encoding === 'utf-16be') {
      text = '';
      const little = this.encoding === 'utf-16le';
      for (let i = 0; i + 1 < bytes.length; i += 2) {
        text += String.fromCharCode(little ? bytes[i] | (bytes[i + 1] << 8) : (bytes[i] << 8) | bytes[i + 1]);
      }
    } else {
      text = '';
      for (let i = 0; i < bytes.length; i++) text += String.fromCharCode(bytes[i]);
    }
    return text;
  }
}

publishAll({ TextEncoder, TextDecoder, atob, btoa });
