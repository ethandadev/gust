// Gust page library, part 7: the DOM surface built on the host tree. Node and element
// methods, geometry, traversal, ranges, parsing, observers, computed styles and the
// constructors pages feature-detect.

const DOM = (op, ...args) => N.dom(op, ...args);
const isHostNode = (value) => {
  const id = N.id(value);
  return id >= 0 && id < 4294967296;
};
function toNode(value) {
  return isHostNode(value) ? value : document.createTextNode(String(value));
}
function childrenOf(node) {
  const out = [];
  for (let child = node.firstChild; child; child = child.nextSibling) out.push(child);
  return out;
}
function insertAll(parent, reference, nodes) {
  for (const item of nodes) parent.insertBefore(toNode(item), reference);
}

// ---------------------------------------------------------------------------------------
// geometry

class DOMRectReadOnly {
  constructor(x = 0, y = 0, width = 0, height = 0) {
    this.x = Number(x);
    this.y = Number(y);
    this.width = Number(width);
    this.height = Number(height);
  }
  get top() {
    return Math.min(this.y, this.y + this.height);
  }
  get left() {
    return Math.min(this.x, this.x + this.width);
  }
  get right() {
    return Math.max(this.x, this.x + this.width);
  }
  get bottom() {
    return Math.max(this.y, this.y + this.height);
  }
  static fromRect(init) {
    init = init || {};
    return new DOMRectReadOnly(init.x, init.y, init.width, init.height);
  }
  toJSON() {
    return { x: this.x, y: this.y, width: this.width, height: this.height, top: this.top, right: this.right, bottom: this.bottom, left: this.left };
  }
}
class DOMRect extends DOMRectReadOnly {
  static fromRect(init) {
    init = init || {};
    return new DOMRect(init.x, init.y, init.width, init.height);
  }
}
class DOMPointReadOnly {
  constructor(x = 0, y = 0, z = 0, w = 1) {
    this.x = Number(x);
    this.y = Number(y);
    this.z = Number(z);
    this.w = Number(w);
  }
  static fromPoint(init) {
    init = init || {};
    return new DOMPointReadOnly(init.x, init.y, init.z, init.w);
  }
  toJSON() {
    return { x: this.x, y: this.y, z: this.z, w: this.w };
  }
}
class DOMPoint extends DOMPointReadOnly {
  static fromPoint(init) {
    init = init || {};
    return new DOMPoint(init.x, init.y, init.z, init.w);
  }
}
class DOMMatrixReadOnly {
  constructor(init) {
    const v = Array.isArray(init) && init.length === 6 ? init : [1, 0, 0, 1, 0, 0];
    this.a = v[0];
    this.b = v[1];
    this.c = v[2];
    this.d = v[3];
    this.e = v[4];
    this.f = v[5];
    this.m11 = v[0];
    this.m12 = v[1];
    this.m21 = v[2];
    this.m22 = v[3];
    this.m41 = v[4];
    this.m42 = v[5];
    this.is2D = true;
    this.isIdentity = v[0] === 1 && v[1] === 0 && v[2] === 0 && v[3] === 1 && v[4] === 0 && v[5] === 0;
  }
  transformPoint(point) {
    point = point || {};
    const x = Number(point.x) || 0;
    const y = Number(point.y) || 0;
    return new DOMPoint(this.a * x + this.c * y + this.e, this.b * x + this.d * y + this.f, 0, 1);
  }
  translate(tx = 0, ty = 0) {
    return new DOMMatrix([this.a, this.b, this.c, this.d, this.a * tx + this.c * ty + this.e, this.b * tx + this.d * ty + this.f]);
  }
  scale(sx = 1, sy = sx) {
    return new DOMMatrix([this.a * sx, this.b * sx, this.c * sy, this.d * sy, this.e, this.f]);
  }
}
class DOMMatrix extends DOMMatrixReadOnly {}

function rectOf(node) {
  const parts = DOM('rect', node).split(',').map(Number);
  return { x: parts[0], y: parts[1], width: parts[2], height: parts[3] };
}
function viewportRect(node) {
  const rect = rectOf(node);
  return new DOMRect(rect.x - (global.scrollX || 0), rect.y - (global.scrollY || 0), rect.width, rect.height);
}

// ---------------------------------------------------------------------------------------
// Node, Element, CharacterData methods

const NODE_POSITION = {
  DISCONNECTED: 1,
  PRECEDING: 2,
  FOLLOWING: 4,
  CONTAINS: 8,
  CONTAINED_BY: 16,
};

const nodeMethods = {
  cloneNode(deep) {
    return DOM('clone', this, !!deep);
  },
  getRootNode() {
    return DOM('root', this);
  },
  isSameNode(other) {
    return N.id(other) === N.id(this);
  },
  isEqualNode(other) {
    if (!other || !isHostNode(other)) return false;
    return DOM('outer', this) === DOM('outer', other) && this.nodeType === other.nodeType;
  },
  hasChildNodes() {
    return !!this.firstChild;
  },
  normalize() {},
  compareDocumentPosition(other) {
    return DOM('position', this, other);
  },
  lookupNamespaceURI() {
    return null;
  },
  isDefaultNamespace() {
    return false;
  },
};
for (const name of Object.keys(nodeMethods)) N.method('Node', name, nodeMethods[name]);

const childNodeMethods = {
  before(...nodes) {
    const parent = this.parentNode;
    if (parent) insertAll(parent, this, nodes);
  },
  after(...nodes) {
    const parent = this.parentNode;
    if (parent) insertAll(parent, this.nextSibling, nodes);
  },
  replaceWith(...nodes) {
    const parent = this.parentNode;
    if (!parent) return;
    insertAll(parent, this, nodes);
    parent.removeChild(this);
  },
};
for (const name of Object.keys(childNodeMethods)) {
  N.method('Element', name, childNodeMethods[name]);
  N.method('CharacterData', name, childNodeMethods[name]);
}
N.method('CharacterData', 'remove', function () {
  const parent = this.parentNode;
  if (parent) parent.removeChild(this);
});
const characterDataMethods = {
  appendData(text) {
    this.data = this.data + String(text);
  },
  insertData(offset, text) {
    const data = this.data;
    this.data = data.slice(0, offset) + String(text) + data.slice(offset);
  },
  deleteData(offset, count) {
    const data = this.data;
    this.data = data.slice(0, offset) + data.slice(offset + count);
  },
  replaceData(offset, count, text) {
    const data = this.data;
    this.data = data.slice(0, offset) + String(text) + data.slice(offset + count);
  },
  substringData(offset, count) {
    return this.data.slice(offset, offset + count);
  },
};
for (const name of Object.keys(characterDataMethods)) N.method('CharacterData', name, characterDataMethods[name]);

const parentNodeMethods = {
  replaceChildren(...nodes) {
    while (this.firstChild) this.removeChild(this.firstChild);
    for (const item of nodes) this.appendChild(toNode(item));
  },
  getElementsByTagName(name) {
    return DOM('byTag', this, String(name).toLowerCase());
  },
  getElementsByClassName(names) {
    return DOM('byClass', this, String(names));
  },
};
for (const name of Object.keys(parentNodeMethods)) {
  N.method('Element', name, parentNodeMethods[name]);
  N.method('DocumentFragment', name, parentNodeMethods[name]);
}
N.method('DocumentFragment', 'getElementById', function (id) {
  return this.querySelector('[id="' + String(id).replace(/"/g, '\\"') + '"]');
});

function matchesSelector(selector) {
  return DOM('matches', this, String(selector));
}

let focusedElement = null;
const elementMethods = {
  matches: matchesSelector,
  webkitMatchesSelector: matchesSelector,
  msMatchesSelector: matchesSelector,
  closest(selector) {
    return DOM('closest', this, String(selector));
  },
  hasAttributes() {
    return DOM('attrNames', this) !== '';
  },
  getAttributeNames() {
    const names = DOM('attrNames', this);
    return names === '' ? [] : names.split('\n');
  },
  toggleAttribute(name, force) {
    const has = this.hasAttribute(name);
    const want = force === undefined ? !has : !!force;
    if (want && !has) this.setAttribute(name, '');
    else if (!want && has) this.removeAttribute(name);
    return want;
  },
  getAttributeNS(ns, name) {
    return this.getAttribute(name);
  },
  setAttributeNS(ns, name, value) {
    this.setAttribute(name, value);
  },
  removeAttributeNS(ns, name) {
    this.removeAttribute(name);
  },
  hasAttributeNS(ns, name) {
    return this.hasAttribute(name);
  },
  getAttributeNode(name) {
    const names = this.getAttributeNames();
    const at = names.indexOf(String(name).toLowerCase());
    return at < 0 ? null : this.attributes[at];
  },
  setAttributeNode(attr) {
    this.setAttribute(attr.name, attr.value);
    return null;
  },
  removeAttributeNode(attr) {
    this.removeAttribute(attr.name);
    return attr;
  },
  insertAdjacentElement(position, element) {
    const parent = this.parentNode;
    switch (String(position).toLowerCase()) {
      case 'beforebegin':
        if (!parent) return null;
        parent.insertBefore(element, this);
        break;
      case 'afterbegin':
        this.insertBefore(element, this.firstChild);
        break;
      case 'beforeend':
        this.appendChild(element);
        break;
      case 'afterend':
        if (!parent) return null;
        parent.insertBefore(element, this.nextSibling);
        break;
      default:
        throw new DOMException(`Failed to execute 'insertAdjacentElement' on 'Element': The value provided ('${position}') is not one of 'beforeBegin', 'afterBegin', 'beforeEnd', or 'afterEnd'.`, 'SyntaxError');
    }
    return element;
  },
  insertAdjacentText(position, text) {
    this.insertAdjacentElement(position, document.createTextNode(String(text)));
  },
  getBoundingClientRect() {
    return viewportRect(this);
  },
  getClientRects() {
    const rect = viewportRect(this);
    return rect.width > 0 || rect.height > 0 ? [rect] : [];
  },
  scrollIntoView() {
    const rect = rectOf(this);
    global.scrollTo(0, rect.y);
  },
  scrollIntoViewIfNeeded() {
    this.scrollIntoView();
  },
  scrollTo() {},
  scrollBy() {},
  scroll() {},
  focus() {
    if (focusedElement === this) return;
    const previous = focusedElement;
    if (previous) {
      previous.dispatchEvent(new FocusEvent('blur', { relatedTarget: this }));
      previous.dispatchEvent(new FocusEvent('focusout', { bubbles: true, relatedTarget: this }));
    }
    focusedElement = this;
    this.dispatchEvent(new FocusEvent('focus', { relatedTarget: previous }));
    this.dispatchEvent(new FocusEvent('focusin', { bubbles: true, relatedTarget: previous }));
  },
  blur() {
    if (focusedElement !== this) return;
    focusedElement = null;
    this.dispatchEvent(new FocusEvent('blur'));
    this.dispatchEvent(new FocusEvent('focusout', { bubbles: true }));
  },
  click() {
    this.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, view: global }));
  },
  attachShadow(init) {
    const root = DOM('shadow', this);
    root.host = this;
    root.mode = init && init.mode ? String(init.mode) : 'open';
    return root;
  },
  animate() {
    return new Animation();
  },
  getAnimations() {
    return [];
  },
  checkVisibility() {
    return true;
  },
  setPointerCapture() {},
  releasePointerCapture() {},
  hasPointerCapture() {
    return false;
  },
  requestFullscreen() {
    return Promise.reject(new TypeError('Fullscreen is not supported.'));
  },
  requestPointerLock() {},
  showPopover() {},
  hidePopover() {},
  togglePopover() {
    return false;
  },
  setHTMLUnsafe(html) {
    this.innerHTML = html;
  },
  select() {},
  setSelectionRange() {},
  setCustomValidity() {},
  checkValidity() {
    return true;
  },
  reportValidity() {
    return true;
  },
  showModal() {
    this.setAttribute('open', '');
  },
  show() {
    this.setAttribute('open', '');
  },
  close() {
    this.removeAttribute('open');
  },
};
for (const name of Object.keys(elementMethods)) N.method('Element', name, elementMethods[name]);

// classList (DOMTokenList), attributes (NamedNodeMap) and collections

function tokensOf(list) {
  const owner = DOM('owner', list);
  return (owner.getAttribute('class') || '').split(/\s+/).filter(Boolean);
}
function writeTokens(list, tokens) {
  DOM('owner', list).setAttribute('class', tokens.join(' '));
}
function checkToken(token, method) {
  token = String(token);
  if (token === '') throw new DOMException(`Failed to execute '${method}' on 'DOMTokenList': The token provided must not be empty.`, 'SyntaxError');
  if (/\s/.test(token)) throw new DOMException(`Failed to execute '${method}' on 'DOMTokenList': The token provided ('${token}') contains HTML space characters, which are not valid in tokens.`, 'InvalidCharacterError');
  return token;
}
const tokenListMethods = {
  item(index) {
    const tokens = tokensOf(this);
    return index >= 0 && index < tokens.length ? tokens[index] : null;
  },
  contains(token) {
    return tokensOf(this).indexOf(String(token)) >= 0;
  },
  add(...tokens) {
    const have = tokensOf(this);
    for (const token of tokens) {
      const t = checkToken(token, 'add');
      if (have.indexOf(t) < 0) have.push(t);
    }
    writeTokens(this, have);
  },
  remove(...tokens) {
    let have = tokensOf(this);
    for (const token of tokens) {
      const t = checkToken(token, 'remove');
      have = have.filter((item) => item !== t);
    }
    writeTokens(this, have);
  },
  toggle(token, force) {
    const t = checkToken(token, 'toggle');
    const have = tokensOf(this);
    const present = have.indexOf(t) >= 0;
    if (present && force !== true) {
      writeTokens(this, have.filter((item) => item !== t));
      return false;
    }
    if (!present && force !== false) {
      have.push(t);
      writeTokens(this, have);
      return true;
    }
    return present;
  },
  replace(oldToken, newToken) {
    const have = tokensOf(this);
    const at = have.indexOf(checkToken(oldToken, 'replace'));
    if (at < 0) return false;
    const next = checkToken(newToken, 'replace');
    have[at] = next;
    writeTokens(this, have.filter((item, index) => item !== next || index === at));
    return true;
  },
  supports() {
    return true;
  },
  toString() {
    return this.value;
  },
  forEach(callback, thisArg) {
    tokensOf(this).forEach((token, index) => callback.call(thisArg, token, index, this));
  },
  keys() {
    return tokensOf(this).map((token, index) => index);
  },
  values() {
    return tokensOf(this);
  },
  entries() {
    return tokensOf(this).map((token, index) => [index, token]);
  },
};
for (const name of Object.keys(tokenListMethods)) N.method('DOMTokenList', name, tokenListMethods[name]);

const namedNodeMapMethods = {
  item(index) {
    return index >= 0 && index < this.length ? this[index] : null;
  },
  getNamedItem(name) {
    name = String(name).toLowerCase();
    for (let i = 0; i < this.length; i++) if (this[i].name === name) return this[i];
    return null;
  },
  getNamedItemNS(ns, name) {
    return this.getNamedItem(name);
  },
  removeNamedItem(name) {
    const attr = this.getNamedItem(name);
    if (!attr) throw new DOMException('The attribute was not found.', 'NotFoundError');
    const copy = { name: attr.name, value: attr.value };
    DOM('owner', this).removeAttribute(name);
    return copy;
  },
  setNamedItem(attr) {
    DOM('owner', this).setAttribute(attr.name, attr.value);
    return null;
  },
};
for (const name of Object.keys(namedNodeMapMethods)) N.method('NamedNodeMap', name, namedNodeMapMethods[name]);

const collectionMethods = {
  forEach(callback, thisArg) {
    for (let i = 0; i < this.length; i++) callback.call(thisArg, this[i], i, this);
  },
  entries() {
    return Array.from(this).map((item, index) => [index, item]);
  },
  keys() {
    return Array.from(this).map((item, index) => index);
  },
  values() {
    return Array.from(this);
  },
  namedItem(name) {
    name = String(name);
    for (let i = 0; i < this.length; i++) {
      const item = this[i];
      if (item.getAttribute('id') === name || item.getAttribute('name') === name) return item;
    }
    return null;
  },
};
for (const name of Object.keys(collectionMethods)) {
  N.method('NodeList', name, collectionMethods[name]);
  N.method('HTMLCollection', name, collectionMethods[name]);
}

class Animation extends EventTarget {
  constructor() {
    super();
    this.playState = 'finished';
    this.currentTime = 0;
    this.finished = Promise.resolve(this);
    this.ready = Promise.resolve(this);
    this.onfinish = null;
    this.oncancel = null;
  }
  play() {}
  pause() {}
  cancel() {}
  finish() {}
  reverse() {}
}

// ---------------------------------------------------------------------------------------
// Document methods

function createEventImpl(type) {
  const name = String(type).toLowerCase();
  const table = {
    event: Event, events: Event, htmlevents: Event, customevent: CustomEvent,
    mouseevent: MouseEvent, mouseevents: MouseEvent, uievent: UIEvent, uievents: UIEvent,
    keyboardevent: KeyboardEvent, focusevent: FocusEvent, messageevent: MessageEvent,
  };
  const Ctor = table[name];
  if (!Ctor) throw new DOMException(`Failed to execute 'createEvent' on 'Document': The provided event type ('${type}') is invalid.`, 'NotSupportedError');
  const event = new Ctor('');
  if (typeof event.initMouseEvent !== 'function' && Ctor === MouseEvent) {
    event.initMouseEvent = function (t, b, c) {
      this.initEvent(t, b, c);
    };
  }
  if (typeof event.initCustomEvent !== 'function' && Ctor === CustomEvent) {
    event.initCustomEvent = function (t, b, c, detail) {
      this.initEvent(t, b, c);
      this.detail = detail === undefined ? null : detail;
    };
  }
  return event;
}

let documentSelection = null;
const documentMethods = {
  createComment(data) {
    return DOM('createComment', String(data));
  },
  createDocumentFragment() {
    return DOM('createFragment');
  },
  createElementNS(ns, name) {
    return this.createElement(String(name));
  },
  createAttribute(name) {
    return { name: String(name).toLowerCase(), value: '', nodeName: String(name).toLowerCase(), specified: true, ownerElement: null };
  },
  createEvent: createEventImpl,
  createRange() {
    return new Range();
  },
  createTreeWalker(root, whatToShow, filter) {
    return new TreeWalker(root, whatToShow, filter);
  },
  createNodeIterator(root, whatToShow, filter) {
    return new NodeIterator(root, whatToShow, filter);
  },
  importNode(node, deep) {
    return DOM('clone', node, !!deep);
  },
  adoptNode(node) {
    const parent = node.parentNode;
    if (parent) parent.removeChild(node);
    return node;
  },
  getElementsByTagName(name) {
    return DOM('byTag', this, String(name).toLowerCase());
  },
  getElementsByClassName(names) {
    return DOM('byClass', this, String(names));
  },
  getElementsByName(name) {
    return this.querySelectorAll('[name="' + String(name).replace(/"/g, '\\"') + '"]');
  },
  elementsFromPoint(x, y) {
    const all = this.querySelectorAll('*');
    const hits = [];
    for (let i = 0; i < all.length; i++) {
      const rect = rectOf(all[i]);
      const left = rect.x - (global.scrollX || 0);
      const top = rect.y - (global.scrollY || 0);
      if (rect.width > 0 && rect.height > 0 && x >= left && x < left + rect.width && y >= top && y < top + rect.height) hits.push(all[i]);
    }
    return hits.reverse();
  },
  elementFromPoint(x, y) {
    const hits = this.elementsFromPoint(x, y);
    return hits.length ? hits[0] : null;
  },
  hasFocus() {
    return true;
  },
  execCommand() {
    return false;
  },
  queryCommandSupported() {
    return false;
  },
  getSelection() {
    return selectionObject;
  },
  open() {
    return this;
  },
  close() {},
  write(...parts) {
    const body = this.body;
    if (body) body.insertAdjacentHTML('beforeend', parts.join(''));
  },
  writeln(...parts) {
    this.write(parts.join('') + '\n');
  },
  append(...nodes) {
    throw new DOMException("Failed to execute 'append' on 'Document': Only one element on document allowed.", 'HierarchyRequestError');
  },
  prepend(...nodes) {
    throw new DOMException("Failed to execute 'prepend' on 'Document': Only one element on document allowed.", 'HierarchyRequestError');
  },
  replaceChildren(...nodes) {
    if (nodes.length) throw new DOMException("Failed to execute 'replaceChildren' on 'Document': Only one element on document allowed.", 'HierarchyRequestError');
  },
  exitFullscreen() {
    return Promise.resolve();
  },
  exitPointerLock() {},
  requestStorageAccess() {
    return Promise.resolve();
  },
  hasStorageAccess() {
    return Promise.resolve(true);
  },
  startViewTransition(callback) {
    const done = Promise.resolve().then(() => (typeof callback === 'function' ? callback() : undefined));
    return { ready: done, finished: done, updateCallbackDone: done, skipTransition() {} };
  },
};
for (const name of Object.keys(documentMethods)) N.method('Document', name, documentMethods[name]);

// Live-ish document properties; the ones that change are refreshed by the lifecycle code.
function setDocumentUrl() {
  document.URL = currentUrl;
  document.documentURI = currentUrl;
  document.baseURI = currentUrl;
}
const documentProperties = {
  characterSet: 'UTF-8',
  charset: 'UTF-8',
  inputEncoding: 'UTF-8',
  contentType: 'text/html',
  compatMode: 'CSS1Compat',
  designMode: 'off',
  dir: '',
  lastModified: '',
  readyState: 'loading',
  referrer: PAGE.referrer,
  domain: (() => {
    const host = currentRecord().host;
    return host === null ? '' : host;
  })(),
  hidden: false,
  visibilityState: 'visible',
  webkitHidden: false,
  webkitVisibilityState: 'visible',
  currentScript: null,
  defaultView: global,
  fullscreenElement: null,
  fullscreenEnabled: false,
  webkitFullscreenElement: null,
  pointerLockElement: null,
  pictureInPictureElement: null,
  pictureInPictureEnabled: false,
  timeline: { currentTime: 0 },
  rootElement: null,
};
for (const key of Object.keys(documentProperties)) document[key] = documentProperties[key];
setDocumentUrl();

// ---------------------------------------------------------------------------------------
// NodeFilter, TreeWalker, NodeIterator

const NodeFilter = {
  FILTER_ACCEPT: 1,
  FILTER_REJECT: 2,
  FILTER_SKIP: 3,
  SHOW_ALL: 0xffffffff,
  SHOW_ELEMENT: 1,
  SHOW_ATTRIBUTE: 2,
  SHOW_TEXT: 4,
  SHOW_CDATA_SECTION: 8,
  SHOW_PROCESSING_INSTRUCTION: 64,
  SHOW_COMMENT: 128,
  SHOW_DOCUMENT: 256,
  SHOW_DOCUMENT_TYPE: 512,
  SHOW_DOCUMENT_FRAGMENT: 1024,
};

function acceptNode(node, whatToShow, filter) {
  const type = node.nodeType;
  if (type < 1 || type > 11 || !((whatToShow >>> 0) & (1 << (type - 1)))) return NodeFilter.FILTER_SKIP;
  if (!filter) return NodeFilter.FILTER_ACCEPT;
  const result = typeof filter === 'function' ? filter(node) : filter.acceptNode(node);
  return result;
}

class TreeWalker {
  constructor(root, whatToShow, filter) {
    this.root = root;
    this.whatToShow = whatToShow === undefined ? 0xffffffff : whatToShow;
    this.filter = filter || null;
    this.currentNode = root;
  }
  _accept(node) {
    return acceptNode(node, this.whatToShow, this.filter);
  }
  parentNode() {
    let node = this.currentNode;
    while (node && node !== this.root) {
      node = node.parentNode;
      if (node && this._accept(node) === NodeFilter.FILTER_ACCEPT) {
        this.currentNode = node;
        return node;
      }
    }
    return null;
  }
  _traverseChildren(first) {
    let node = first ? this.currentNode.firstChild : this.currentNode.lastChild;
    while (node) {
      const result = this._accept(node);
      if (result === NodeFilter.FILTER_ACCEPT) {
        this.currentNode = node;
        return node;
      }
      if (result === NodeFilter.FILTER_SKIP) {
        const child = first ? node.firstChild : node.lastChild;
        if (child) {
          node = child;
          continue;
        }
      }
      for (;;) {
        const sibling = first ? node.nextSibling : node.previousSibling;
        if (sibling) {
          node = sibling;
          break;
        }
        const parent = node.parentNode;
        if (!parent || parent === this.root || parent === this.currentNode) return null;
        node = parent;
      }
    }
    return null;
  }
  firstChild() {
    return this._traverseChildren(true);
  }
  lastChild() {
    return this._traverseChildren(false);
  }
  _traverseSiblings(next) {
    let node = this.currentNode;
    if (node === this.root) return null;
    for (;;) {
      let sibling = next ? node.nextSibling : node.previousSibling;
      while (sibling) {
        node = sibling;
        const result = this._accept(node);
        if (result === NodeFilter.FILTER_ACCEPT) {
          this.currentNode = node;
          return node;
        }
        sibling = next ? node.firstChild : node.lastChild;
        if (result === NodeFilter.FILTER_REJECT || !sibling) sibling = next ? node.nextSibling : node.previousSibling;
      }
      node = node.parentNode;
      if (!node || node === this.root) return null;
      if (this._accept(node) === NodeFilter.FILTER_ACCEPT) return null;
    }
  }
  nextSibling() {
    return this._traverseSiblings(true);
  }
  previousSibling() {
    return this._traverseSiblings(false);
  }
  nextNode() {
    let node = this.currentNode;
    let result = NodeFilter.FILTER_ACCEPT;
    for (;;) {
      while (result !== NodeFilter.FILTER_REJECT && node.firstChild) {
        node = node.firstChild;
        result = this._accept(node);
        if (result === NodeFilter.FILTER_ACCEPT) {
          this.currentNode = node;
          return node;
        }
      }
      let sibling = null;
      let probe = node;
      while (probe) {
        if (probe === this.root) return null;
        sibling = probe.nextSibling;
        if (sibling) break;
        probe = probe.parentNode;
      }
      if (!sibling) return null;
      node = sibling;
      result = this._accept(node);
      if (result === NodeFilter.FILTER_ACCEPT) {
        this.currentNode = node;
        return node;
      }
    }
  }
  previousNode() {
    let node = this.currentNode;
    while (node !== this.root) {
      let sibling = node.previousSibling;
      while (sibling) {
        node = sibling;
        let result = this._accept(node);
        while (result !== NodeFilter.FILTER_REJECT && node.lastChild) {
          node = node.lastChild;
          result = this._accept(node);
        }
        if (result === NodeFilter.FILTER_ACCEPT) {
          this.currentNode = node;
          return node;
        }
        sibling = node.previousSibling;
      }
      if (node === this.root || !node.parentNode) return null;
      node = node.parentNode;
      if (this._accept(node) === NodeFilter.FILTER_ACCEPT) {
        this.currentNode = node;
        return node;
      }
    }
    return null;
  }
}

class NodeIterator {
  constructor(root, whatToShow, filter) {
    this.root = root;
    this.whatToShow = whatToShow === undefined ? 0xffffffff : whatToShow;
    this.filter = filter || null;
    this.referenceNode = root;
    this.pointerBeforeReferenceNode = true;
  }
  _step(forward) {
    let node = this.referenceNode;
    let before = this.pointerBeforeReferenceNode;
    for (;;) {
      if (forward) {
        if (!before) {
          let next = node.firstChild;
          if (!next) {
            let probe = node;
            while (probe && probe !== this.root && !probe.nextSibling) probe = probe.parentNode;
            next = probe && probe !== this.root ? probe.nextSibling : null;
          }
          if (!next) return null;
          node = next;
        }
        before = false;
      } else {
        if (before) {
          if (node === this.root) return null;
          let prev = node.previousSibling;
          if (prev) {
            while (prev.lastChild) prev = prev.lastChild;
            node = prev;
          } else {
            node = node.parentNode;
            if (!node) return null;
          }
        }
        before = true;
      }
      if (acceptNode(node, this.whatToShow, this.filter) === NodeFilter.FILTER_ACCEPT) {
        this.referenceNode = node;
        this.pointerBeforeReferenceNode = before;
        return node;
      }
    }
  }
  nextNode() {
    return this._step(true);
  }
  previousNode() {
    return this._step(false);
  }
  detach() {}
}

// ---------------------------------------------------------------------------------------
// Range and Selection

function nodeLength(node) {
  const data = node.nodeType === 3 || node.nodeType === 8 ? node.data : null;
  return data !== null && data !== undefined ? data.length : childrenOf(node).length;
}
function nodeIndex(node) {
  let index = 0;
  for (let sibling = node.previousSibling; sibling; sibling = sibling.previousSibling) index++;
  return index;
}
function commonAncestor(a, b) {
  for (let x = a; x; x = x.parentNode) {
    for (let y = b; y; y = y.parentNode) if (x === y) return x;
  }
  return null;
}

class AbstractRange {
  get collapsed() {
    return this.startContainer === this.endContainer && this.startOffset === this.endOffset;
  }
}
class StaticRange extends AbstractRange {
  constructor(init) {
    super();
    this.startContainer = init.startContainer;
    this.startOffset = init.startOffset;
    this.endContainer = init.endContainer;
    this.endOffset = init.endOffset;
  }
}
class Range extends AbstractRange {
  constructor() {
    super();
    this.startContainer = document;
    this.startOffset = 0;
    this.endContainer = document;
    this.endOffset = 0;
  }
  get commonAncestorContainer() {
    return commonAncestor(this.startContainer, this.endContainer) || document;
  }
  setStart(node, offset) {
    this.startContainer = node;
    this.startOffset = offset;
    if (this._after()) this.collapse(true);
  }
  setEnd(node, offset) {
    this.endContainer = node;
    this.endOffset = offset;
    if (this._after()) this.collapse(false);
  }
  _after() {
    if (this.startContainer === this.endContainer) return this.startOffset > this.endOffset;
    return !!(this.startContainer.compareDocumentPosition(this.endContainer) & NODE_POSITION.PRECEDING);
  }
  setStartBefore(node) {
    this.setStart(node.parentNode, nodeIndex(node));
  }
  setStartAfter(node) {
    this.setStart(node.parentNode, nodeIndex(node) + 1);
  }
  setEndBefore(node) {
    this.setEnd(node.parentNode, nodeIndex(node));
  }
  setEndAfter(node) {
    this.setEnd(node.parentNode, nodeIndex(node) + 1);
  }
  collapse(toStart) {
    if (toStart) {
      this.endContainer = this.startContainer;
      this.endOffset = this.startOffset;
    } else {
      this.startContainer = this.endContainer;
      this.startOffset = this.endOffset;
    }
  }
  selectNode(node) {
    const parent = node.parentNode;
    this.setStart(parent, nodeIndex(node));
    this.setEnd(parent, nodeIndex(node) + 1);
  }
  selectNodeContents(node) {
    this.startContainer = node;
    this.startOffset = 0;
    this.endContainer = node;
    this.endOffset = nodeLength(node);
  }
  cloneRange() {
    const range = new Range();
    range.startContainer = this.startContainer;
    range.startOffset = this.startOffset;
    range.endContainer = this.endContainer;
    range.endOffset = this.endOffset;
    return range;
  }
  detach() {}
  toString() {
    if (this.collapsed) return '';
    if (this.startContainer === this.endContainer && this.startContainer.nodeType === 3) {
      return this.startContainer.data.slice(this.startOffset, this.endOffset);
    }
    return this.commonAncestorContainer.textContent || '';
  }
  deleteContents() {
    if (this.startContainer === this.endContainer && this.startContainer.nodeType === 3) {
      const data = this.startContainer.data;
      this.startContainer.data = data.slice(0, this.startOffset) + data.slice(this.endOffset);
      this.endOffset = this.startOffset;
      return;
    }
    if (this.startContainer === this.endContainer) {
      const kids = childrenOf(this.startContainer).slice(this.startOffset, this.endOffset);
      for (const kid of kids) this.startContainer.removeChild(kid);
      this.endOffset = this.startOffset;
    }
  }
  extractContents() {
    const fragment = document.createDocumentFragment();
    if (this.startContainer === this.endContainer && this.startContainer.nodeType !== 3) {
      for (const kid of childrenOf(this.startContainer).slice(this.startOffset, this.endOffset)) fragment.appendChild(kid);
      this.endOffset = this.startOffset;
    } else {
      fragment.appendChild(document.createTextNode(this.toString()));
      this.deleteContents();
    }
    return fragment;
  }
  cloneContents() {
    const fragment = document.createDocumentFragment();
    if (this.startContainer === this.endContainer && this.startContainer.nodeType !== 3) {
      for (const kid of childrenOf(this.startContainer).slice(this.startOffset, this.endOffset)) fragment.appendChild(kid.cloneNode(true));
    } else {
      fragment.appendChild(document.createTextNode(this.toString()));
    }
    return fragment;
  }
  insertNode(node) {
    const container = this.startContainer;
    if (container.nodeType === 3) {
      const parent = container.parentNode;
      const tail = container.data.slice(this.startOffset);
      container.data = container.data.slice(0, this.startOffset);
      const reference = container.nextSibling;
      parent.insertBefore(node, reference);
      if (tail) parent.insertBefore(document.createTextNode(tail), node.nextSibling);
    } else {
      container.insertBefore(node, childrenOf(container)[this.startOffset] || null);
    }
  }
  surroundContents(parent) {
    const contents = this.extractContents();
    parent.appendChild(contents);
    this.insertNode(parent);
  }
  compareBoundaryPoints() {
    return 0;
  }
  comparePoint() {
    return 0;
  }
  isPointInRange() {
    return false;
  }
  intersectsNode() {
    return false;
  }
  createContextualFragment(html) {
    return DOM('parse', String(html));
  }
  getBoundingClientRect() {
    return new DOMRect();
  }
  getClientRects() {
    return [];
  }
}

class Selection {
  constructor() {
    Object.defineProperty(this, '_ranges', { value: [], writable: true });
    this.type = 'None';
    this.direction = 'none';
  }
  get rangeCount() {
    return this._ranges.length;
  }
  get anchorNode() {
    return this._ranges.length ? this._ranges[0].startContainer : null;
  }
  get anchorOffset() {
    return this._ranges.length ? this._ranges[0].startOffset : 0;
  }
  get focusNode() {
    return this._ranges.length ? this._ranges[0].endContainer : null;
  }
  get focusOffset() {
    return this._ranges.length ? this._ranges[0].endOffset : 0;
  }
  get isCollapsed() {
    return !this._ranges.length || this._ranges[0].collapsed;
  }
  getRangeAt(index) {
    if (index < 0 || index >= this._ranges.length) throw new DOMException('Index is out of range.', 'IndexSizeError');
    return this._ranges[index];
  }
  addRange(range) {
    this._ranges = [range];
    this.type = range.collapsed ? 'Caret' : 'Range';
  }
  removeRange() {
    this._ranges = [];
    this.type = 'None';
  }
  removeAllRanges() {
    this._ranges = [];
    this.type = 'None';
  }
  empty() {
    this.removeAllRanges();
  }
  collapse(node, offset) {
    const range = new Range();
    range.setStart(node, offset || 0);
    range.collapse(true);
    this.addRange(range);
  }
  setPosition(node, offset) {
    this.collapse(node, offset);
  }
  collapseToStart() {}
  collapseToEnd() {}
  extend() {}
  selectAllChildren(node) {
    const range = new Range();
    range.selectNodeContents(node);
    this.addRange(range);
  }
  deleteFromDocument() {
    if (this._ranges.length) this._ranges[0].deleteContents();
  }
  containsNode() {
    return false;
  }
  toString() {
    return this._ranges.length ? this._ranges[0].toString() : '';
  }
}
const selectionObject = new Selection();

// ---------------------------------------------------------------------------------------
// DOMParser, XMLSerializer, DOMImplementation

class ParsedDocument {
  constructor(fragment, type) {
    Object.defineProperty(this, '_root', { value: fragment });
    this.contentType = type;
    this.nodeType = 9;
    this.nodeName = '#document';
    this.readyState = 'complete';
    this.defaultView = null;
    this.characterSet = 'UTF-8';
    this.URL = currentUrl;
    this.documentURI = currentUrl;
  }
  get documentElement() {
    return this._root.querySelector('html') || this._root.firstElementChild;
  }
  get body() {
    return this._root.querySelector('body') || this._root.querySelector('*');
  }
  get head() {
    return this._root.querySelector('head');
  }
  get title() {
    const title = this._root.querySelector('title');
    return title ? title.textContent : '';
  }
  get firstChild() {
    return this._root.firstChild;
  }
  get childNodes() {
    return this._root.childNodes;
  }
  get children() {
    return this._root.children;
  }
  get textContent() {
    return null;
  }
  querySelector(selector) {
    return this._root.querySelector(selector);
  }
  querySelectorAll(selector) {
    return this._root.querySelectorAll(selector);
  }
  getElementById(id) {
    return this._root.querySelector('[id="' + String(id).replace(/"/g, '\\"') + '"]');
  }
  getElementsByTagName(name) {
    return DOM('byTag', this._root, String(name).toLowerCase());
  }
  getElementsByClassName(names) {
    return DOM('byClass', this._root, String(names));
  }
  createElement(name) {
    return document.createElement(name);
  }
  createTextNode(text) {
    return document.createTextNode(text);
  }
  createDocumentFragment() {
    return document.createDocumentFragment();
  }
  importNode(node, deep) {
    return DOM('clone', node, !!deep);
  }
}

class DOMParser {
  parseFromString(text, type) {
    type = String(type);
    if (['text/html', 'text/xml', 'application/xml', 'application/xhtml+xml', 'image/svg+xml'].indexOf(type) < 0) {
      throw new TypeError(`Failed to execute 'parseFromString' on 'DOMParser': The provided value '${type}' is not a valid enum value of type SupportedType.`);
    }
    return new ParsedDocument(DOM('parse', String(text)), type);
  }
}
class XMLSerializer {
  serializeToString(node) {
    if (node instanceof ParsedDocument) return DOM('html', node._root);
    return DOM('outer', node);
  }
}
class DOMImplementation {
  createHTMLDocument(title) {
    const doc = new ParsedDocument(DOM('parse', '<html><head><title></title></head><body></body></html>'), 'text/html');
    if (title !== undefined) doc._root.querySelector('title').textContent = String(title);
    return doc;
  }
  createDocument() {
    return new ParsedDocument(DOM('createFragment'), 'application/xml');
  }
  hasFeature() {
    return true;
  }
}
document.implementation = new DOMImplementation();

// ---------------------------------------------------------------------------------------
// MutationObserver (records come from the host, delivered after the microtask checkpoint)

const mutationObservers = [];
let observing = false;
class MutationRecord {
  constructor(init) {
    this.type = init.type;
    this.target = init.target;
    this.addedNodes = init.addedNodes || [];
    this.removedNodes = init.removedNodes || [];
    this.previousSibling = init.previousSibling || null;
    this.nextSibling = init.nextSibling || null;
    this.attributeName = init.attributeName === undefined ? null : init.attributeName;
    this.attributeNamespace = null;
    this.oldValue = init.oldValue === undefined ? null : init.oldValue;
  }
}
class MutationObserver {
  constructor(callback) {
    if (typeof callback !== 'function') {
      throw new TypeError("Failed to construct 'MutationObserver': The callback provided as parameter 1 is not a function.");
    }
    Object.defineProperty(this, '_callback', { value: callback });
    Object.defineProperty(this, '_targets', { value: [], writable: true });
    Object.defineProperty(this, '_queue', { value: [], writable: true });
  }
  observe(target, options) {
    if (!target || !isHostNode(target)) throw new TypeError("Failed to execute 'observe' on 'MutationObserver': parameter 1 is not of type 'Node'.");
    options = options || {};
    const config = {
      childList: !!options.childList,
      subtree: !!options.subtree,
      attributes: options.attributes === undefined ? options.attributeFilter !== undefined || options.attributeOldValue !== undefined : !!options.attributes,
      characterData: options.characterData === undefined ? options.characterDataOldValue !== undefined : !!options.characterData,
      attributeOldValue: !!options.attributeOldValue,
      characterDataOldValue: !!options.characterDataOldValue,
      attributeFilter: options.attributeFilter ? Array.from(options.attributeFilter).map(String) : null,
    };
    if (!config.childList && !config.attributes && !config.characterData) {
      throw new TypeError("Failed to execute 'observe' on 'MutationObserver': The options object must set at least one of 'attributes', 'characterData', or 'childList' to true.");
    }
    for (const entry of this._targets) {
      if (entry.target === target) {
        entry.config = config;
        return;
      }
    }
    this._targets.push({ target, config });
    if (mutationObservers.indexOf(this) < 0) mutationObservers.push(this);
    if (!observing) {
      observing = true;
      DOM('record', document, true);
    }
  }
  disconnect() {
    this._targets = [];
    this._queue = [];
    const at = mutationObservers.indexOf(this);
    if (at >= 0) mutationObservers.splice(at, 1);
  }
  takeRecords() {
    const out = this._queue;
    this._queue = [];
    return out;
  }
}

function containsNode(ancestor, node) {
  for (let current = node; current; current = current.parentNode) if (current === ancestor) return true;
  return false;
}

N.entry('mutations', function (json) {
  const records = JSON.parse(json);
  const delivered = [];
  for (const raw of records) {
    const target = DOM('node', raw[1]);
    const record = { type: raw[0], target };
    if (raw[0] === 'attributes') {
      record.attributeName = raw[2];
      record.oldValue = raw[3];
    } else if (raw[0] === 'characterData') {
      record.oldValue = raw[2];
    } else {
      record.addedNodes = raw[2].map((id) => DOM('node', id));
      record.removedNodes = raw[3].map((id) => DOM('node', id));
      record.previousSibling = raw[4] >= 0 ? DOM('node', raw[4]) : null;
      record.nextSibling = raw[5] >= 0 ? DOM('node', raw[5]) : null;
    }
    for (const observer of mutationObservers) {
      for (const entry of observer._targets) {
        const config = entry.config;
        const direct = entry.target === target;
        if (!direct && !(config.subtree && containsNode(entry.target, target))) continue;
        if (record.type === 'childList' && !config.childList) continue;
        if (record.type === 'attributes') {
          if (!config.attributes) continue;
          if (config.attributeFilter && config.attributeFilter.indexOf(record.attributeName) < 0) continue;
        }
        if (record.type === 'characterData' && !config.characterData) continue;
        const copy = new MutationRecord(record);
        if (record.type === 'attributes' && !config.attributeOldValue) copy.oldValue = null;
        if (record.type === 'characterData' && !config.characterDataOldValue) copy.oldValue = null;
        observer._queue.push(copy);
        if (delivered.indexOf(observer) < 0) delivered.push(observer);
        break;
      }
    }
  }
  for (const observer of delivered) {
    const queue = observer.takeRecords();
    if (!queue.length) continue;
    try {
      observer._callback.call(observer, queue, observer);
    } catch (error) {
      reportError(error);
    }
  }
});

// ---------------------------------------------------------------------------------------
// IntersectionObserver and ResizeObserver

const intersectionObservers = [];
const resizeObservers = [];

class IntersectionObserverEntry {
  constructor(target, rect, ratio, intersecting) {
    this.target = target;
    this.boundingClientRect = rect;
    this.intersectionRect = intersecting ? rect : new DOMRectReadOnly();
    this.rootBounds = new DOMRectReadOnly(0, 0, viewportWidth, viewportHeight);
    this.intersectionRatio = ratio;
    this.isIntersecting = intersecting;
    this.time = N.now();
  }
}
function intersectionOf(node) {
  const rect = viewportRect(node);
  if (rect.width === 0 && rect.height === 0) {
    // No layout information: treat as visible so lazy content still loads.
    return { rect, ratio: 1, intersecting: true };
  }
  const left = Math.max(rect.left, 0);
  const top = Math.max(rect.top, 0);
  const right = Math.min(rect.right, viewportWidth);
  const bottom = Math.min(rect.bottom, viewportHeight);
  const area = Math.max(0, right - left) * Math.max(0, bottom - top);
  const total = rect.width * rect.height;
  const ratio = total > 0 ? area / total : 0;
  return { rect, ratio, intersecting: area > 0 || (total === 0 && ratio === 0 && left <= right && top <= bottom) };
}
class IntersectionObserver {
  constructor(callback, options) {
    if (typeof callback !== 'function') {
      throw new TypeError("Failed to construct 'IntersectionObserver': The callback provided as parameter 1 is not a function.");
    }
    options = options || {};
    Object.defineProperty(this, '_callback', { value: callback });
    Object.defineProperty(this, '_targets', { value: [], writable: true });
    Object.defineProperty(this, '_queue', { value: [], writable: true });
    this.root = options.root || null;
    this.rootMargin = options.rootMargin === undefined ? '0px' : String(options.rootMargin);
    const thresholds = options.threshold === undefined ? [0] : Array.isArray(options.threshold) ? options.threshold : [options.threshold];
    this.thresholds = thresholds.map(Number);
    intersectionObservers.push(this);
  }
  observe(target) {
    for (const entry of this._targets) if (entry.target === target) return;
    this._targets.push({ target, state: null });
    this._schedule();
  }
  unobserve(target) {
    this._targets = this._targets.filter((entry) => entry.target !== target);
  }
  disconnect() {
    this._targets = [];
    const at = intersectionObservers.indexOf(this);
    if (at >= 0) intersectionObservers.splice(at, 1);
  }
  takeRecords() {
    const out = this._queue;
    this._queue = [];
    return out;
  }
  _schedule() {
    if (this._scheduled) return;
    this._scheduled = true;
    hostSetTimeout(() => {
      this._scheduled = false;
      this._check();
    }, 0);
  }
  _check() {
    const entries = [];
    for (const entry of this._targets) {
      const now = intersectionOf(entry.target);
      if (entry.state === null || entry.state !== now.intersecting) {
        entry.state = now.intersecting;
        entries.push(new IntersectionObserverEntry(entry.target, now.rect, now.ratio, now.intersecting));
      }
    }
    if (entries.length) {
      try {
        this._callback.call(this, entries, this);
      } catch (error) {
        reportError(error);
      }
    }
  }
}
class ResizeObserverEntry {
  constructor(target, rect) {
    this.target = target;
    this.contentRect = rect;
    const box = [{ inlineSize: rect.width, blockSize: rect.height }];
    this.borderBoxSize = box;
    this.contentBoxSize = box;
    this.devicePixelContentBoxSize = box;
  }
}
class ResizeObserver {
  constructor(callback) {
    if (typeof callback !== 'function') {
      throw new TypeError("Failed to construct 'ResizeObserver': The callback provided as parameter 1 is not a function.");
    }
    Object.defineProperty(this, '_callback', { value: callback });
    Object.defineProperty(this, '_targets', { value: [], writable: true });
    resizeObservers.push(this);
  }
  observe(target) {
    for (const entry of this._targets) if (entry.target === target) return;
    this._targets.push({ target, size: null });
    hostSetTimeout(() => this._check(), 0);
  }
  unobserve(target) {
    this._targets = this._targets.filter((entry) => entry.target !== target);
  }
  disconnect() {
    this._targets = [];
    const at = resizeObservers.indexOf(this);
    if (at >= 0) resizeObservers.splice(at, 1);
  }
  _check() {
    const entries = [];
    for (const entry of this._targets) {
      const rect = rectOf(entry.target);
      const key = rect.width + 'x' + rect.height;
      if (entry.size !== key) {
        entry.size = key;
        entries.push(new ResizeObserverEntry(entry.target, new DOMRectReadOnly(0, 0, rect.width, rect.height)));
      }
    }
    if (entries.length) {
      try {
        this._callback.call(this, entries, this);
      } catch (error) {
        reportError(error);
      }
    }
  }
}
function recheckObservers() {
  for (const observer of intersectionObservers.slice()) observer._check();
  for (const observer of resizeObservers.slice()) observer._check();
}
global.addEventListener('scroll', recheckObservers);
global.addEventListener('resize', recheckObservers);

// ---------------------------------------------------------------------------------------
// getComputedStyle

class CSSStyleDeclaration {
  constructor() {
    throw new TypeError('Illegal constructor');
  }
}
function kebab(name) {
  return name.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());
}
function getComputedStyleImpl(element, pseudo) {
  if (!element || !isHostNode(element)) {
    throw new TypeError("Failed to execute 'getComputedStyle' on 'Window': parameter 1 is not of type 'Element'.");
  }
  const values = {};
  const order = [];
  for (const line of DOM('computed', element).split('\n')) {
    const at = line.indexOf(': ');
    if (at > 0) {
      values[line.slice(0, at)] = line.slice(at + 2);
      order.push(line.slice(0, at));
    }
  }
  const target = Object.create(CSSStyleDeclaration.prototype);
  const methods = {
    getPropertyValue: (name) => (kebab(String(name)) in values ? values[kebab(String(name))] : ''),
    getPropertyPriority: () => '',
    item: (index) => (index >= 0 && index < order.length ? order[index] : ''),
    setProperty() {},
    removeProperty: () => '',
    getPropertyCSSValue: () => null,
  };
  return new Proxy(target, {
    get(object, key) {
      if (typeof key === 'symbol') return Reflect.get(object, key);
      if (key === 'length') return order.length;
      if (key === 'cssText') return order.map((name) => name + ': ' + values[name] + ';').join(' ');
      if (key === 'parentRule') return null;
      if (key === 'cssFloat') return values.float || 'none';
      if (key in methods) return methods[key];
      const name = kebab(key);
      return name in values ? values[name] : key in object ? Reflect.get(object, key) : '';
    },
    set() {
      return true;
    },
    has(object, key) {
      return typeof key === 'string' && (kebab(key) in values || key in methods || key in object);
    },
  });
}

// ---------------------------------------------------------------------------------------
// CSSOM: stylesheets built from text; they do not restyle the page.

class StyleSheet {}
class CSSRule {
  constructor() {
    this.parentRule = null;
    this.parentStyleSheet = null;
  }
}
CSSRule.STYLE_RULE = 1;
CSSRule.IMPORT_RULE = 3;
CSSRule.MEDIA_RULE = 4;
CSSRule.FONT_FACE_RULE = 5;
CSSRule.KEYFRAMES_RULE = 7;
class CSSStyleRule extends CSSRule {
  constructor(selector, body, sheet) {
    super();
    this.type = 1;
    this.selectorText = selector;
    this.parentStyleSheet = sheet;
    const style = {};
    const names = [];
    body.split(';').forEach((part) => {
      const at = part.indexOf(':');
      if (at > 0) {
        const name = part.slice(0, at).trim().toLowerCase();
        style[name] = part.slice(at + 1).trim();
        names.push(name);
      }
    });
    this.style = {
      cssText: body.trim(),
      length: names.length,
      getPropertyValue: (name) => style[String(name).toLowerCase()] || '',
      setProperty: (name, value) => {
        style[String(name).toLowerCase()] = String(value);
      },
      removeProperty: (name) => {
        const old = style[name] || '';
        delete style[name];
        return old;
      },
      item: (index) => names[index] || '',
    };
    for (const name of names) this.style[name.replace(/-([a-z])/g, (m, c) => c.toUpperCase())] = style[name];
  }
  get cssText() {
    return this.selectorText + ' { ' + this.style.cssText + ' }';
  }
}
class CSSMediaRule extends CSSRule {
  constructor(media, rules, sheet) {
    super();
    this.type = 4;
    this.media = { mediaText: media, length: 1, item: () => media };
    this.cssRules = rules;
    this.parentStyleSheet = sheet;
  }
  get cssText() {
    return '@media ' + this.media.mediaText + ' { ' + this.cssRules.map((r) => r.cssText).join(' ') + ' }';
  }
}
class CSSRuleList {}
function parseRules(text, sheet) {
  const rules = [];
  text = String(text).replace(/\/\*[\s\S]*?\*\//g, '');
  let i = 0;
  while (i < text.length) {
    const open = text.indexOf('{', i);
    if (open < 0) break;
    const head = text.slice(i, open).trim();
    let depth = 1;
    let j = open + 1;
    while (j < text.length && depth > 0) {
      if (text[j] === '{') depth++;
      else if (text[j] === '}') depth--;
      j++;
    }
    const body = text.slice(open + 1, j - 1);
    if (head.indexOf('@media') === 0) rules.push(new CSSMediaRule(head.slice(6).trim(), parseRules(body, sheet), sheet));
    else if (head) rules.push(new CSSStyleRule(head, body, sheet));
    i = j;
  }
  return rules;
}
class CSSStyleSheet extends StyleSheet {
  constructor(options) {
    super();
    options = options || {};
    this.cssRules = [];
    this.rules = this.cssRules;
    this.disabled = false;
    this.media = { mediaText: options.media ? String(options.media) : '', length: 0 };
    this.ownerNode = null;
    this.ownerRule = null;
    this.parentStyleSheet = null;
    this.href = null;
    this.title = null;
    this.type = 'text/css';
  }
  replaceSync(text) {
    this.cssRules.length = 0;
    for (const rule of parseRules(text, this)) this.cssRules.push(rule);
  }
  replace(text) {
    this.replaceSync(text);
    return Promise.resolve(this);
  }
  insertRule(rule, index) {
    const parsed = parseRules(rule, this);
    if (!parsed.length) throw new DOMException('Failed to parse the rule.', 'SyntaxError');
    this.cssRules.splice(index === undefined ? 0 : index, 0, parsed[0]);
    return index === undefined ? 0 : index;
  }
  deleteRule(index) {
    if (index < 0 || index >= this.cssRules.length) throw new DOMException('Index is out of range.', 'IndexSizeError');
    this.cssRules.splice(index, 1);
  }
  addRule(selector, style, index) {
    this.insertRule(selector + '{' + style + '}', index);
    return -1;
  }
  removeRule(index) {
    this.deleteRule(index || 0);
  }
}
class StyleSheetList {}
document.adoptedStyleSheets = [];
document.styleSheets = [];

// ---------------------------------------------------------------------------------------
// customElements, FontFace, canvas and media stubs

const elementDefinitions = {};
const elementWaiters = {};
class CustomElementRegistry {
  define(name, constructor, options) {
    name = String(name);
    if (!/^[a-z][a-z0-9._]*-[a-z0-9._-]*$/.test(name)) {
      throw new DOMException(`Failed to execute 'define' on 'CustomElementRegistry': "${name}" is not a valid custom element name`, 'SyntaxError');
    }
    if (elementDefinitions[name]) {
      throw new DOMException(`Failed to execute 'define' on 'CustomElementRegistry': the name "${name}" has already been used with this registry`, 'NotSupportedError');
    }
    if (typeof constructor !== 'function') throw new TypeError("Failed to execute 'define' on 'CustomElementRegistry': parameter 2 is not of type 'Function'.");
    elementDefinitions[name] = constructor;
    const waiters = elementWaiters[name];
    if (waiters) {
      delete elementWaiters[name];
      for (const resolve of waiters) resolve(constructor);
    }
    // Existing elements get the lifecycle callbacks (instances are not upgraded to the class).
    const proto = constructor.prototype;
    if (proto && typeof proto.connectedCallback === 'function') {
      const all = document.querySelectorAll(name);
      for (let i = 0; i < all.length; i++) {
        try {
          proto.connectedCallback.call(all[i]);
        } catch (error) {
          reportError(error);
        }
      }
    }
  }
  get(name) {
    return elementDefinitions[String(name)];
  }
  getName(constructor) {
    for (const name of Object.keys(elementDefinitions)) if (elementDefinitions[name] === constructor) return name;
    return null;
  }
  whenDefined(name) {
    name = String(name);
    if (elementDefinitions[name]) return Promise.resolve(elementDefinitions[name]);
    return new Promise((resolve) => {
      (elementWaiters[name] = elementWaiters[name] || []).push(resolve);
    });
  }
  upgrade() {}
}

class FontFace {
  constructor(family, source, descriptors) {
    descriptors = descriptors || {};
    this.family = String(family);
    this.style = descriptors.style || 'normal';
    this.weight = descriptors.weight || 'normal';
    this.stretch = descriptors.stretch || 'normal';
    this.unicodeRange = descriptors.unicodeRange || 'U+0-10FFFF';
    this.display = descriptors.display || 'auto';
    this.status = 'unloaded';
    this.loaded = Promise.resolve(this);
  }
  load() {
    this.status = 'loaded';
    return Promise.resolve(this);
  }
}
class FontFaceSet extends EventTarget {
  constructor() {
    super();
    Object.defineProperty(this, '_faces', { value: [] });
    this.status = 'loaded';
    this.ready = Promise.resolve(this);
    this.onloading = null;
    this.onloadingdone = null;
    this.onloadingerror = null;
  }
  get size() {
    return this._faces.length;
  }
  add(face) {
    this._faces.push(face);
    return this;
  }
  delete(face) {
    const at = this._faces.indexOf(face);
    if (at >= 0) this._faces.splice(at, 1);
    return at >= 0;
  }
  has(face) {
    return this._faces.indexOf(face) >= 0;
  }
  clear() {
    this._faces.length = 0;
  }
  check() {
    return true;
  }
  load() {
    return Promise.resolve([]);
  }
  forEach(callback, thisArg) {
    this._faces.forEach((face) => callback.call(thisArg, face, face, this));
  }
}
document.fonts = new FontFaceSet();

class TimeRanges {
  constructor() {
    this.length = 0;
  }
  start() {
    throw new DOMException('The index provided is greater than or equal to the maximum bound.', 'IndexSizeError');
  }
  end() {
    throw new DOMException('The index provided is greater than or equal to the maximum bound.', 'IndexSizeError');
  }
}
class MediaError {
  constructor(code, message) {
    this.code = code;
    this.message = message || '';
  }
}
MediaError.MEDIA_ERR_ABORTED = 1;
MediaError.MEDIA_ERR_NETWORK = 2;
MediaError.MEDIA_ERR_DECODE = 3;
MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED = 4;

class CanvasGradient {
  addColorStop() {}
}
class CanvasPattern {}
class Path2D {
  constructor() {}
  addPath() {}
  moveTo() {}
  lineTo() {}
  closePath() {}
  rect() {}
  arc() {}
  bezierCurveTo() {}
  quadraticCurveTo() {}
}
class ImageData {
  constructor(a, b, c) {
    if (typeof a === 'number') {
      this.width = a;
      this.height = b;
      this.data = new Array(a * b * 4).fill(0);
    } else {
      this.data = a;
      this.width = b;
      this.height = c === undefined ? a.length / 4 / b : c;
    }
  }
}
class ImageBitmap {
  constructor() {
    this.width = 0;
    this.height = 0;
  }
  close() {}
}
class CanvasRenderingContext2D {}
class WebGLRenderingContext {}
class OffscreenCanvas extends EventTarget {
  constructor(width, height) {
    super();
    this.width = width;
    this.height = height;
  }
  getContext() {
    return null;
  }
  convertToBlob() {
    return Promise.reject(new DOMException('OffscreenCanvas is not supported.', 'NotSupportedError'));
  }
}
class TextMetrics {
  constructor(width) {
    this.width = width;
    this.actualBoundingBoxLeft = 0;
    this.actualBoundingBoxRight = width;
    this.actualBoundingBoxAscent = 0;
    this.actualBoundingBoxDescent = 0;
  }
}
const canvasNoops = [
  'beginPath', 'closePath', 'moveTo', 'lineTo', 'arc', 'arcTo', 'rect', 'roundRect', 'ellipse',
  'quadraticCurveTo', 'bezierCurveTo', 'fill', 'stroke', 'clip', 'save', 'restore', 'scale',
  'rotate', 'translate', 'transform', 'setTransform', 'resetTransform', 'drawImage', 'fillText',
  'strokeText', 'strokeRect', 'putImageData', 'setLineDash', 'drawFocusIfNeeded',
];
for (const name of canvasNoops) N.method('CanvasRenderingContext2D', name, function () {});
N.method('CanvasRenderingContext2D', 'measureText', function (text) {
  return new TextMetrics(String(text).length * 6);
});
N.method('CanvasRenderingContext2D', 'createLinearGradient', () => new CanvasGradient());
N.method('CanvasRenderingContext2D', 'createRadialGradient', () => new CanvasGradient());
N.method('CanvasRenderingContext2D', 'createConicGradient', () => new CanvasGradient());
N.method('CanvasRenderingContext2D', 'createPattern', () => new CanvasPattern());
N.method('CanvasRenderingContext2D', 'getImageData', (x, y, w, h) => new ImageData(Math.max(1, w | 0), Math.max(1, h | 0)));
N.method('CanvasRenderingContext2D', 'createImageData', (w, h) => new ImageData(Math.max(1, w | 0), Math.max(1, h | 0)));
N.method('CanvasRenderingContext2D', 'getLineDash', () => []);
N.method('CanvasRenderingContext2D', 'isPointInPath', () => false);
N.method('CanvasRenderingContext2D', 'isPointInStroke', () => false);
N.method('CanvasRenderingContext2D', 'getTransform', () => new DOMMatrix());

class AudioContext extends EventTarget {
  constructor() {
    super();
    this.state = 'suspended';
    this.sampleRate = 44100;
    this.currentTime = 0;
    this.destination = { channelCount: 2, maxChannelCount: 2 };
  }
  resume() {
    this.state = 'running';
    return Promise.resolve();
  }
  suspend() {
    this.state = 'suspended';
    return Promise.resolve();
  }
  close() {
    this.state = 'closed';
    return Promise.resolve();
  }
  createGain() {
    return { gain: { value: 1, setValueAtTime() {}, linearRampToValueAtTime() {} }, connect() {}, disconnect() {} };
  }
  createMediaElementSource() {
    return { connect() {}, disconnect() {} };
  }
  decodeAudioData() {
    return Promise.reject(new DOMException('Audio decoding is not supported.', 'EncodingError'));
  }
}

class Worker extends EventTarget {
  constructor(url) {
    super();
    this.onmessage = null;
    this.onerror = null;
    hostSetTimeout(() => {
      this.dispatchEvent(new ErrorEvent('error', { message: 'Workers are not supported in this engine.' }));
    }, 0);
  }
  postMessage() {}
  terminate() {}
}

class TrustedTypePolicy {
  constructor(name, rules) {
    this.name = name;
    this._rules = rules || {};
  }
  createHTML(input) {
    return this._rules.createHTML ? this._rules.createHTML(input) : input;
  }
  createScript(input) {
    return this._rules.createScript ? this._rules.createScript(input) : input;
  }
  createScriptURL(input) {
    return this._rules.createScriptURL ? this._rules.createScriptURL(input) : input;
  }
}
// ---------------------------------------------------------------------------------------
// lifecycle: readyState and the load events, driven by the embedder after the scripts ran

N.entry('loaded', function () {
  document.readyState = 'interactive';
  document.dispatchEvent(new Event('readystatechange'));
  document.dispatchEvent(new Event('DOMContentLoaded', { bubbles: true }));
  document.readyState = 'complete';
  document.dispatchEvent(new Event('readystatechange'));
  global.dispatchEvent(new Event('load'));
  global.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: false }));
  const sheets = document.querySelectorAll('style');
  for (let i = 0; i < sheets.length; i++) {
    const sheet = new CSSStyleSheet();
    sheet.ownerNode = sheets[i];
    sheet.replaceSync(sheets[i].textContent);
    document.styleSheets.push(sheet);
  }
});

publishAll({
  DOMRect,
  DOMRectReadOnly,
  DOMPoint,
  DOMPointReadOnly,
  DOMMatrix,
  DOMMatrixReadOnly,
  NodeFilter,
  TreeWalker,
  NodeIterator,
  AbstractRange,
  StaticRange,
  Range,
  Selection,
  getSelection: () => selectionObject,
  DOMParser,
  XMLSerializer,
  DOMImplementation,
  MutationObserver,
  MutationRecord,
  IntersectionObserver,
  IntersectionObserverEntry,
  ResizeObserver,
  ResizeObserverEntry,
  getComputedStyle: getComputedStyleImpl,
  CSSStyleSheet,
  CSSStyleDeclaration,
  StyleSheet,
  StyleSheetList,
  CSSRule,
  CSSRuleList,
  CSSStyleRule,
  CSSMediaRule,
  customElements: new CustomElementRegistry(),
  CustomElementRegistry,
  FontFace,
  FontFaceSet,
  TimeRanges,
  MediaError,
  CanvasGradient,
  CanvasPattern,
  Path2D,
  ImageData,
  ImageBitmap,
  CanvasRenderingContext2D,
  WebGLRenderingContext,
  OffscreenCanvas,
  TextMetrics,
  AudioContext,
  webkitAudioContext: AudioContext,
  Worker,
  SharedWorker: Worker,
  TrustedTypePolicy,
  Animation,
});
