// A minimal `Intl` for the "en-US" locale, written in JavaScript. Evaluated once per Realm
// right after prelude.js, while the temporary `__gust*` hooks are still available.
//
// Supported: Intl.getCanonicalLocales, Intl.Locale (parsing only), Intl.NumberFormat,
// Intl.DateTimeFormat, Intl.Collator, Intl.PluralRules, Intl.ListFormat,
// Intl.RelativeTimeFormat and Intl.Segmenter, each with resolvedOptions/supportedLocalesOf,
// plus the locale-sensitive methods of Number, BigInt, Date and String.
//
// Every locale resolves to "en-US" formatting. Time zones: UTC, fixed offsets and the host's
// local zone are exact; any other IANA zone name is accepted but formatted in the local zone
// (there is no time-zone database).
(function () {
  'use strict';
  const defineGlobal = __gustDefineGlobal;
  const hostTimeZone = __gustTimeZone;
  const zoneAbbreviation = __gustZoneAbbr;
  const defineProperty = Object.defineProperty;
  const ownKeys = Reflect.ownKeys;
  const dateNow = Date.now;
  const DatePrototype = Date.prototype;
  const dateValue = DatePrototype.valueOf;
  const originalLocaleCompare = String.prototype.localeCompare;
  void originalLocaleCompare;

  function install(target, methods) {
    for (const key of ownKeys(methods)) {
      defineProperty(target, key, {
        value: methods[key], writable: true, enumerable: false, configurable: true,
      });
    }
  }
  function tag(target, name) {
    defineProperty(target, Symbol.toStringTag, {
      value: name, writable: false, enumerable: false, configurable: true,
    });
  }
  function isObject(value) {
    return (typeof value === 'object' && value !== null) || typeof value === 'function';
  }
  const pad = (value, width) => String(value).padStart(width, '0');

  // ---- Locales --------------------------------------------------------------------
  const LANGUAGE_TAG = /^(?:[a-z]{2,3}|[a-z]{5,8})(?:-[a-z]{4})?(?:-(?:[a-z]{2}|[0-9]{3}))?(?:-(?:[a-z0-9]{5,8}|[0-9][a-z0-9]{3}))*(?:-[a-wy-z0-9](?:-[a-z0-9]{2,8})+)*(?:-x(?:-[a-z0-9]{1,8})+)?$/i;
  function canonicalizeTag(tagText) {
    if (!LANGUAGE_TAG.test(tagText)) throw new RangeError('Incorrect locale information provided');
    const parts = tagText.split('-');
    const out = [parts[0].toLowerCase()];
    let inExtension = false;
    for (let index = 1; index < parts.length; index++) {
      const part = parts[index];
      if (inExtension || part.length === 1) {
        inExtension = true;
        out.push(part.toLowerCase());
      } else if (part.length === 4 && /^[a-z]+$/i.test(part) && index === 1) {
        out.push(part[0].toUpperCase() + part.slice(1).toLowerCase());
      } else if (part.length === 2 || (part.length === 3 && /^[0-9]+$/.test(part))) {
        out.push(part.toUpperCase());
      } else {
        out.push(part.toLowerCase());
      }
    }
    return out.join('-');
  }
  const localeSlots = new WeakMap();
  function canonicalizeLocaleList(locales) {
    if (locales === undefined) return [];
    if (typeof locales === 'string') return [canonicalizeTag(locales)];
    if (isObject(locales) && localeSlots.has(locales)) return [localeSlots.get(locales).tag];
    if (locales === null) throw new TypeError('Incorrect locale information provided');
    const object = Object(locales);
    const length = Math.min(Math.max(Math.trunc(+object.length) || 0, 0), 2 ** 32);
    const seen = [];
    for (let index = 0; index < length; index++) {
      if (!(index in object)) continue;
      const item = object[index];
      if (typeof item !== 'string' && !isObject(item)) {
        throw new TypeError('Incorrect locale information provided');
      }
      const text = isObject(item) && localeSlots.has(item) ? localeSlots.get(item).tag : canonicalizeTag(String(item));
      if (!seen.includes(text)) seen.push(text);
    }
    return seen;
  }
  function resolveLocale(locales) {
    const requested = canonicalizeLocaleList(locales);
    for (const text of requested) {
      const base = text.replace(/-u(-[a-z0-9]{2,8})+/i, '');
      const language = base.split('-')[0];
      if (language === 'en') return base === 'en' ? 'en' : 'en-US';
    }
    return 'en-US';
  }
  function supportedLocalesOf(locales) {
    return canonicalizeLocaleList(locales).filter((text) => text.split('-')[0] === 'en');
  }
  function getOption(options, name, allowed, fallback) {
    if (options === undefined) return fallback;
    let value = options[name];
    if (value === undefined) return fallback;
    value = String(value);
    if (allowed !== undefined && !allowed.includes(value)) {
      throw new RangeError('Value ' + value + ' out of range for Intl options property ' + name);
    }
    return value;
  }
  function getNumberOption(options, name, minimum, maximum, fallback) {
    if (options === undefined) return fallback;
    let value = options[name];
    if (value === undefined) return fallback;
    value = Number(value);
    if (value !== value || value < minimum || value > maximum) {
      throw new RangeError(name + ' value is out of range.');
    }
    return Math.floor(value);
  }
  function coerceOptions(options) {
    if (options === undefined) return undefined;
    if (options === null) throw new TypeError('Cannot convert undefined or null to object');
    return Object(options);
  }
  function makeConstructor(name, length, initialize) {
    const slots = new WeakMap();
    const Constructor = {
      [name]: function (...args) {
        const instance = new.target === undefined
          ? Object.create(Constructor.prototype) : this;
        slots.set(instance, initialize(...args));
        return instance;
      },
    }[name];
    defineProperty(Constructor, 'length', { value: length, configurable: true });
    function slotsOf(value, method) {
      const slot = isObject(value) ? slots.get(value) : undefined;
      if (slot === undefined) {
        throw new TypeError('Method Intl.' + name + '.prototype.' + method + ' called on incompatible receiver');
      }
      return slot;
    }
    install(Constructor, { supportedLocalesOf });
    tag(Constructor.prototype, 'Intl.' + name);
    return { Constructor, slotsOf };
  }

  // ---- Decimal arithmetic on digit strings -------------------------------------------
  // A decimal is { digits, point }: the value is 0.DIGITS * 10^point (digits has no leading
  // zero unless the value is zero, which is { digits: '0', point: 1 }).
  const ZERO = { digits: '0', point: 1 };
  function decimalOf(number) {
    if (number === 0) return ZERO;
    const text = String(number);
    let mantissa = text;
    let exponent = 0;
    const e = text.indexOf('e');
    if (e >= 0) {
      mantissa = text.slice(0, e);
      exponent = Number(text.slice(e + 1));
    }
    const dot = mantissa.indexOf('.');
    let digits = mantissa.replace('.', '');
    let point = (dot < 0 ? mantissa.length : dot) + exponent;
    const lead = digits.length - digits.replace(/^0+/, '').length;
    digits = digits.slice(lead);
    point -= lead;
    digits = digits.replace(/0+$/, '');
    return digits === '' ? ZERO : { digits, point };
  }
  function decimalOfBigInt(value) {
    if (value === 0n) return ZERO;
    const text = String(value);
    return { digits: text.replace(/0+$/, ''), point: text.length };
  }
  function shiftPoint(decimal, places) {
    return decimal.digits === '0' ? decimal : { digits: decimal.digits, point: decimal.point + places };
  }
  // Keeps `keep` leading digits, rounding half away from zero.
  function roundDecimal(decimal, keep) {
    const { digits, point } = decimal;
    if (digits === '0' || keep >= digits.length) return decimal;
    if (keep < 0) return ZERO;
    const power = 10n ** BigInt(digits.length - keep);
    let quotient = BigInt(digits) / power;
    if (BigInt(digits) % power * 2n >= power) quotient += 1n;
    if (quotient === 0n) return ZERO;
    const text = String(quotient);
    return { digits: text.replace(/0+$/, ''), point: point + (text.length - keep) };
  }
  function splitDecimal(decimal) {
    const { digits, point } = decimal;
    if (digits === '0') return { integer: '0', fraction: '' };
    if (point <= 0) return { integer: '0', fraction: '0'.repeat(-point) + digits };
    if (point >= digits.length) return { integer: digits + '0'.repeat(point - digits.length), fraction: '' };
    return { integer: digits.slice(0, point), fraction: digits.slice(point) };
  }

  // ---- NumberFormat -----------------------------------------------------------------
  const CURRENCY_SYMBOLS = {
    USD: '$', EUR: '€', GBP: '£', JPY: '¥', INR: '₹', CNY: 'CN¥',
    KRW: '₩', CAD: 'CA$', AUD: 'A$', MXN: 'MX$', BRL: 'R$', NZD: 'NZ$', HKD: 'HK$',
    ILS: '₪', VND: '₫', TWD: 'NT$', XAF: 'FCFA', XOF: 'F CFA', PHP: '₱',
  };
  const CURRENCY_NARROW = { CAD: '$', AUD: '$', MXN: '$', NZD: '$', HKD: '$', TWD: '$', CNY: '¥', RUB: '₽', PLN: 'zł', SEK: 'kr', NOK: 'kr', DKK: 'kr', TRY: '₺', UAH: '₴', KRW: '₩' };
  const CURRENCY_NAMES = {
    USD: ['US dollar', 'US dollars'], EUR: ['euro', 'euros'], GBP: ['British pound', 'British pounds'],
    JPY: ['Japanese yen', 'Japanese yen'], CAD: ['Canadian dollar', 'Canadian dollars'],
    AUD: ['Australian dollar', 'Australian dollars'], CNY: ['Chinese yuan', 'Chinese yuan'],
    INR: ['Indian rupee', 'Indian rupees'], MXN: ['Mexican peso', 'Mexican pesos'],
    BRL: ['Brazilian real', 'Brazilian reals'], CHF: ['Swiss franc', 'Swiss francs'],
  };
  const CURRENCY_DIGITS = { JPY: 0, KRW: 0, VND: 0, CLP: 0, ISK: 0, UGX: 0, XAF: 0, XOF: 0, BHD: 3, KWD: 3, OMR: 3, JOD: 3, TND: 3 };
  const UNITS = {
    byte: ['byte', 'byte', 'bytes'], kilobyte: ['kB', 'kB', 'kilobytes'], megabyte: ['MB', 'MB', 'megabytes'],
    gigabyte: ['GB', 'GB', 'gigabytes'], terabyte: ['TB', 'TB', 'terabytes'], petabyte: ['PB', 'PB', 'petabytes'],
    bit: ['bit', 'bit', 'bits'], kilobit: ['kb', 'kb', 'kilobits'], megabit: ['Mb', 'Mb', 'megabits'],
    millisecond: ['ms', 'ms', 'milliseconds'], second: ['sec', 's', 'seconds'], minute: ['min', 'm', 'minutes'],
    hour: ['hr', 'h', 'hours'], day: ['day', 'd', 'days'], week: ['wk', 'w', 'weeks'],
    month: ['mth', 'm', 'months'], year: ['yr', 'y', 'years'],
    meter: ['m', 'm', 'meters'], kilometer: ['km', 'km', 'kilometers'], centimeter: ['cm', 'cm', 'centimeters'],
    millimeter: ['mm', 'mm', 'millimeters'], mile: ['mi', 'mi', 'miles'], foot: ['ft', '′', 'feet'],
    inch: ['in', '″', 'inches'], gram: ['g', 'g', 'grams'], kilogram: ['kg', 'kg', 'kilograms'],
    pound: ['lb', '#', 'pounds'], ounce: ['oz', 'oz', 'ounces'], liter: ['L', 'L', 'liters'],
    milliliter: ['mL', 'mL', 'milliliters'], celsius: ['°C', '°C', 'degrees Celsius'],
    fahrenheit: ['°F', '°', 'degrees Fahrenheit'], percent: ['%', '%', 'percent'],
    degree: ['deg', '°', 'degrees'],
  };
  const UNIT_COMPOUND = { 'kilometer-per-hour': ['km/h', 'km/h', 'kilometers per hour'], 'mile-per-hour': ['mph', 'mph', 'miles per hour'], 'meter-per-second': ['m/s', 'm/s', 'meters per second'] };
  function unitText(unit, display, plural) {
    const entry = UNIT_COMPOUND[unit] || UNITS[unit];
    if (entry === undefined) throw new RangeError('Invalid unit argument for Intl.NumberFormat() \'' + unit + '\'');
    if (display === 'long') {
      if (plural || !entry[2].endsWith('s')) return entry[2];
      return entry[2].replace(/s( |$)/, '$1').replace(/^feet/, 'foot').replace(/^inches/, 'inch');
    }
    const text = display === 'narrow' ? entry[1] : entry[0];
    if (display === 'short' && plural && ['day', 'byte'].includes(unit)) return unit + 's';
    return text;
  }
  const COMPACT = [[12, 'T', ' trillion'], [9, 'B', ' billion'], [6, 'M', ' million'], [3, 'K', ' thousand']];

  const numberFormat = makeConstructor('NumberFormat', 0, (locales, options) => {
    const locale = resolveLocale(locales);
    options = coerceOptions(options);
    getOption(options, 'localeMatcher', ['lookup', 'best fit'], 'best fit');
    const slot = { locale };
    slot.style = getOption(options, 'style', ['decimal', 'percent', 'currency', 'unit'], 'decimal');
    let currency = getOption(options, 'currency', undefined, undefined);
    if (currency !== undefined && !/^[a-z]{3}$/i.test(currency)) {
      throw new RangeError('Invalid currency code : ' + currency);
    }
    if (slot.style === 'currency' && currency === undefined) {
      throw new TypeError('Currency code is required with currency style.');
    }
    if (currency !== undefined) currency = currency.toUpperCase();
    const currencyDisplay = getOption(options, 'currencyDisplay', ['code', 'symbol', 'narrowSymbol', 'name'], 'symbol');
    const currencySign = getOption(options, 'currencySign', ['standard', 'accounting'], 'standard');
    const unit = getOption(options, 'unit', undefined, undefined);
    const unitDisplay = getOption(options, 'unitDisplay', ['short', 'narrow', 'long'], 'short');
    if (slot.style === 'unit') {
      if (unit === undefined) throw new TypeError('Unit is required with unit style.');
      unitText(unit, 'short', false);
    }
    if (slot.style === 'currency') {
      slot.currency = currency;
      slot.currencyDisplay = currencyDisplay;
      slot.currencySign = currencySign;
    }
    if (slot.style === 'unit') {
      slot.unit = unit;
      slot.unitDisplay = unitDisplay;
    }
    slot.notation = getOption(options, 'notation', ['standard', 'scientific', 'engineering', 'compact'], 'standard');
    const currencyDigits = slot.style === 'currency' ? (CURRENCY_DIGITS[currency] ?? 2) : undefined;
    const defaultMin = slot.style === 'currency' ? currencyDigits : 0;
    const defaultMax = slot.style === 'currency' ? currencyDigits : slot.style === 'percent' ? 0 : 3;
    slot.minimumIntegerDigits = getNumberOption(options, 'minimumIntegerDigits', 1, 21, 1);
    const minFrac = options === undefined ? undefined : options.minimumFractionDigits;
    const maxFrac = options === undefined ? undefined : options.maximumFractionDigits;
    const minSig = options === undefined ? undefined : options.minimumSignificantDigits;
    const maxSig = options === undefined ? undefined : options.maximumSignificantDigits;
    if (minSig !== undefined || maxSig !== undefined) {
      slot.minimumSignificantDigits = getNumberOption(options, 'minimumSignificantDigits', 1, 21, 1);
      slot.maximumSignificantDigits = getNumberOption(options, 'maximumSignificantDigits', slot.minimumSignificantDigits, 21, 21);
    } else if (minFrac !== undefined || maxFrac !== undefined) {
      let minimum = getNumberOption(options, 'minimumFractionDigits', 0, 100, undefined);
      let maximum = getNumberOption(options, 'maximumFractionDigits', 0, 100, undefined);
      if (minimum === undefined) minimum = Math.min(defaultMin, maximum);
      else if (maximum === undefined) maximum = Math.max(defaultMax, minimum);
      else if (minimum > maximum) throw new RangeError('maximumFractionDigits value is out of range.');
      slot.minimumFractionDigits = minimum;
      slot.maximumFractionDigits = maximum;
    } else if (slot.notation === 'compact') {
      slot.compactRounding = true;
      slot.minimumFractionDigits = 0;
      slot.maximumFractionDigits = 0;
    } else {
      slot.minimumFractionDigits = defaultMin;
      slot.maximumFractionDigits = defaultMax;
    }
    slot.compactDisplay = getOption(options, 'compactDisplay', ['short', 'long'], 'short');
    let grouping = options === undefined ? undefined : options.useGrouping;
    if (grouping === undefined) grouping = slot.notation === 'compact' ? 'min2' : 'auto';
    else if (grouping === true || grouping === 'true') grouping = 'always';
    else if (grouping === false || grouping === 'false' || grouping === '' || grouping === null || grouping === 0) grouping = false;
    else if (!['min2', 'auto', 'always'].includes(String(grouping))) throw new RangeError('Value ' + grouping + ' out of range for Intl.NumberFormat options property useGrouping');
    else grouping = String(grouping);
    slot.useGrouping = grouping;
    slot.signDisplay = getOption(options, 'signDisplay', ['auto', 'never', 'always', 'exceptZero', 'negative'], 'auto');
    slot.trailingZeroDisplay = getOption(options, 'trailingZeroDisplay', ['auto', 'stripIfInteger'], 'auto');
    return slot;
  });
  const NumberFormat = numberFormat.Constructor;

  function numberParts(slot, input) {
    let negative = false;
    let decimal;
    let special;
    if (typeof input === 'bigint') {
      negative = input < 0n;
      decimal = decimalOfBigInt(negative ? -input : input);
    } else {
      let value = typeof input === 'number' ? input : Number(input);
      if (typeof input === 'string' && /^\s*[+-]?0[xob]/i.test(input) === false) value = Number(input);
      if (value !== value) special = 'NaN';
      else {
        negative = value < 0 || Object.is(value, -0);
        value = Math.abs(value);
        if (value === Infinity) special = '∞';
        else decimal = decimalOf(value);
      }
    }
    const parts = [];
    let isZero = false;
    let compactSuffix = null;
    if (special === undefined) {
      if (slot.style === 'percent') decimal = shiftPoint(decimal, 2);
      let exponent = null;
      if (slot.notation === 'compact') {
        const magnitude = decimal.digits === '0' ? 0 : decimal.point - 1;
        for (const [power, short, long] of COMPACT) {
          if (magnitude >= power) {
            decimal = shiftPoint(decimal, -power);
            compactSuffix = slot.compactDisplay === 'long' ? long : short;
            break;
          }
        }
      } else if (slot.notation === 'scientific' || slot.notation === 'engineering') {
        const magnitude = decimal.digits === '0' ? 0 : decimal.point - 1;
        exponent = slot.notation === 'scientific' ? magnitude : Math.floor(magnitude / 3) * 3;
        decimal = shiftPoint(decimal, -exponent);
      }
      let rounded;
      if (slot.maximumSignificantDigits !== undefined) {
        rounded = roundDecimal(decimal, slot.maximumSignificantDigits);
      } else if (slot.compactRounding) {
        const integerDigits = decimal.digits === '0' ? 1 : Math.max(decimal.point, 1);
        rounded = integerDigits === 1 ? roundDecimal(decimal, 2) : roundDecimal(decimal, decimal.point);
        if (decimal.digits === '0') rounded = decimal;
      } else {
        rounded = roundDecimal(decimal, decimal.point + slot.maximumFractionDigits);
      }
      if (compactSuffix !== null && rounded.digits !== '0' && rounded.point > 3 && compactSuffix !== null) {
        // 999.9K rounds up to 1000K: promote to the next unit.
        const index = COMPACT.findIndex((entry) => entry[1] === compactSuffix.trim()[0] || entry[2] === compactSuffix);
        if (index > 0) {
          const next = COMPACT[index - 1];
          rounded = shiftPoint(rounded, -(next[0] - COMPACT[index][0]));
          compactSuffix = slot.compactDisplay === 'long' ? next[2] : next[1];
        }
      }
      isZero = rounded.digits === '0';
      let { integer, fraction } = splitDecimal(rounded);
      if (slot.maximumSignificantDigits !== undefined) {
        const have = (integer === '0' ? '' : integer).length + fraction.length;
        let need = slot.minimumSignificantDigits - (integer === '0' && fraction === '' ? 1 : have);
        if (integer === '0') {
          const lead = fraction.length - fraction.replace(/^0+/, '').length;
          need = slot.minimumSignificantDigits - (fraction.length - lead);
        }
        if (need > 0) fraction += '0'.repeat(need);
        fraction = fraction.replace(/0+$/, (zeros) => {
          const minimumLength = Math.max(0, fraction.length - zeros.length);
          const keepFor = (() => {
            const significant = (integer === '0' ? fraction.replace(/^0+/, '') : integer + fraction);
            const trimmed = significant.replace(/0+$/, '');
            return Math.max(slot.minimumSignificantDigits - (integer === '0' ? trimmed.length : integer.length + 0), 0);
          })();
          void minimumLength;
          return zeros.length > keepFor ? '' : zeros;
        });
        if (need > 0) {
          const target = integer === '0'
            ? (fraction.length - (fraction.length - fraction.replace(/^0+/, '').length)) : 0;
          void target;
          const wanted = slot.minimumSignificantDigits - (integer === '0' ? 0 : integer.length);
          if (integer !== '0' && fraction.length < wanted) fraction = fraction.padEnd(wanted, '0');
          if (integer === '0' && fraction.replace(/^0+/, '').length < slot.minimumSignificantDigits) {
            const lead = fraction.length - fraction.replace(/^0+/, '').length;
            fraction = fraction.padEnd(lead + slot.minimumSignificantDigits, '0');
          }
        }
      } else {
        fraction = fraction.padEnd(slot.minimumFractionDigits, '0');
        const trimmed = fraction.replace(/0+$/, '');
        fraction = trimmed.length >= slot.minimumFractionDigits ? trimmed : fraction.slice(0, Math.max(trimmed.length, slot.minimumFractionDigits));
        if (slot.trailingZeroDisplay === 'stripIfInteger' && /^0*$/.test(fraction)) fraction = '';
      }
      integer = integer.padStart(slot.minimumIntegerDigits, '0');
      const groups = [];
      const wantGroups = slot.useGrouping === 'always' || (slot.useGrouping === 'auto')
        || (slot.useGrouping === 'min2' && integer.length >= 5);
      if (wantGroups && integer.length > 3) {
        let rest = integer;
        while (rest.length > 3) {
          groups.unshift(rest.slice(-3));
          rest = rest.slice(0, -3);
        }
        groups.unshift(rest);
      } else {
        groups.push(integer);
      }
      groups.forEach((group, index) => {
        if (index > 0) parts.push({ type: 'group', value: ',' });
        parts.push({ type: 'integer', value: group });
      });
      if (fraction !== '') {
        parts.push({ type: 'decimal', value: '.' });
        parts.push({ type: 'fraction', value: fraction });
      }
      if (exponent !== null) {
        parts.push({ type: 'exponentSeparator', value: 'E' });
        if (exponent < 0) parts.push({ type: 'exponentMinusSign', value: '-' });
        parts.push({ type: 'exponentInteger', value: String(Math.abs(exponent)) });
      }
    } else {
      parts.push({ type: special === 'NaN' ? 'nan' : 'infinity', value: special });
    }
    // Sign.
    let sign = '';
    const display = slot.signDisplay;
    const effectiveNegative = negative && !(special === 'NaN');
    if (display === 'auto') sign = effectiveNegative ? '-' : '';
    else if (display === 'always') sign = effectiveNegative ? '-' : '+';
    else if (display === 'exceptZero') sign = special === 'NaN' || isZero ? '' : effectiveNegative ? '-' : '+';
    else if (display === 'negative') sign = effectiveNegative && !isZero ? '-' : '';
    if (display === 'never') sign = '';
    const accounting = slot.style === 'currency' && slot.currencySign === 'accounting' && sign === '-';
    const result = [];
    const signPart = sign === '-' ? { type: 'minusSign', value: '-' } : sign === '+' ? { type: 'plusSign', value: '+' } : null;
    if (slot.style === 'currency') {
      const code = slot.currency;
      const piece = (() => {
        if (slot.currencyDisplay === 'code') return code;
        if (slot.currencyDisplay === 'name') return null;
        if (slot.currencyDisplay === 'narrowSymbol') return CURRENCY_NARROW[code] ?? CURRENCY_SYMBOLS[code] ?? code;
        return CURRENCY_SYMBOLS[code] ?? code;
      })();
      if (piece === null) {
        const names = CURRENCY_NAMES[code] ?? [code, code];
        if (signPart) result.push(signPart);
        result.push(...parts);
        if (compactSuffix !== null) result.push({ type: 'compact', value: compactSuffix.trim() });
        result.push({ type: 'literal', value: ' ' });
        const one = !isZero && parts.length === 1 && parts[0].value === '1';
        result.push({ type: 'currency', value: one ? names[0] : names[1] });
        return result;
      }
      if (accounting) result.push({ type: 'literal', value: '(' });
      else if (signPart) result.push(signPart);
      result.push({ type: 'currency', value: piece });
      if (/[A-Za-z]$/.test(piece)) result.push({ type: 'literal', value: ' ' });
      result.push(...parts);
      if (compactSuffix !== null) result.push({ type: 'compact', value: compactSuffix.trim() });
      if (accounting) result.push({ type: 'literal', value: ')' });
      return result;
    }
    if (signPart) result.push(signPart);
    result.push(...parts);
    if (compactSuffix !== null) {
      if (compactSuffix.startsWith(' ')) result.push({ type: 'literal', value: ' ' });
      result.push({ type: 'compact', value: compactSuffix.trim() });
    }
    if (slot.style === 'percent') result.push({ type: 'percentSign', value: '%' });
    if (slot.style === 'unit') {
      const plural = !(parts.length === 1 && parts[0].value === '1');
      const text = unitText(slot.unit, slot.unitDisplay, plural);
      const spaced = slot.unitDisplay === 'long' || (slot.unitDisplay === 'short' && !/^[%°]/.test(text) && !text.startsWith('°'));
      if (spaced) result.push({ type: 'literal', value: ' ' });
      result.push({ type: 'unit', value: text });
    }
    return result;
  }
  function toNumeric(value) {
    if (typeof value === 'bigint') return value;
    if (typeof value === 'string') {
      const trimmed = value.trim();
      if (/^[+-]?\d+$/.test(trimmed) && trimmed.replace(/^[+-]/, '').length > 15) {
        return BigInt(trimmed);
      }
      return Number(value);
    }
    return +value;
  }
  function formatNumber(slot, value) {
    return numberParts(slot, toNumeric(value)).map((part) => part.value).join('');
  }
  const numberFormatMethods = {
    formatToParts(value) {
      return numberParts(numberFormat.slotsOf(this, 'formatToParts'), toNumeric(value));
    },
    formatRange(start, end) {
      const slot = numberFormat.slotsOf(this, 'formatRange');
      if (start === undefined || end === undefined) throw new TypeError('start and end are required');
      return formatNumber(slot, start) + '–' + formatNumber(slot, end);
    },
    formatRangeToParts(start, end) {
      const slot = numberFormat.slotsOf(this, 'formatRangeToParts');
      return [...numberParts(slot, toNumeric(start)).map((p) => ({ ...p, source: 'startRange' })),
        { type: 'literal', value: '–', source: 'shared' },
        ...numberParts(slot, toNumeric(end)).map((p) => ({ ...p, source: 'endRange' }))];
    },
    resolvedOptions() {
      const slot = numberFormat.slotsOf(this, 'resolvedOptions');
      const result = { locale: slot.locale, numberingSystem: 'latn', style: slot.style };
      for (const key of ['currency', 'currencyDisplay', 'currencySign', 'unit', 'unitDisplay']) {
        if (slot[key] !== undefined) result[key] = slot[key];
      }
      result.minimumIntegerDigits = slot.minimumIntegerDigits;
      if (slot.maximumSignificantDigits !== undefined) {
        result.minimumSignificantDigits = slot.minimumSignificantDigits;
        result.maximumSignificantDigits = slot.maximumSignificantDigits;
      } else {
        result.minimumFractionDigits = slot.minimumFractionDigits;
        result.maximumFractionDigits = slot.maximumFractionDigits;
      }
      result.useGrouping = slot.useGrouping;
      result.notation = slot.notation;
      if (slot.notation === 'compact') result.compactDisplay = slot.compactDisplay;
      result.signDisplay = slot.signDisplay;
      result.roundingIncrement = 1;
      result.roundingMode = 'halfExpand';
      result.roundingPriority = 'auto';
      result.trailingZeroDisplay = slot.trailingZeroDisplay;
      return result;
    },
  };
  install(NumberFormat.prototype, numberFormatMethods);
  const boundFormats = new WeakMap();
  defineProperty(NumberFormat.prototype, 'format', {
    configurable: true,
    enumerable: false,
    get() {
      const slot = numberFormat.slotsOf(this, 'format');
      let bound = boundFormats.get(this);
      if (bound === undefined) {
        bound = (value) => formatNumber(slot, value);
        defineProperty(bound, 'name', { value: '', configurable: true });
        boundFormats.set(this, bound);
      }
      return bound;
    },
  });

  // ---- DateTimeFormat ---------------------------------------------------------------------
  const WEEKDAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
  const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
  const DATE_FIELDS = ['weekday', 'era', 'year', 'month', 'day'];
  const TIME_FIELDS = ['dayPeriod', 'hour', 'minute', 'second', 'fractionalSecondDigits'];

  function resolveTimeZone(value) {
    if (value === undefined) return { name: hostTimeZone(), kind: 'local' };
    const text = String(value);
    const lower = text.toLowerCase();
    if (['utc', 'gmt', 'etc/utc', 'etc/gmt', 'etc/uct', 'uct', 'etc/zulu', 'zulu', 'z'].includes(lower)) {
      return { name: 'UTC', kind: 'utc' };
    }
    const offset = /^([+-])(\d{2})(?::?(\d{2}))?$/.exec(text);
    if (offset) {
      const minutes = (+offset[2]) * 60 + (+(offset[3] || 0));
      if (+offset[2] > 23 || +(offset[3] || 0) > 59) throw new RangeError('Invalid time zone specified: ' + text);
      const signed = offset[1] === '-' ? -minutes : minutes;
      const name = offset[1] + offset[2] + ':' + (offset[3] || '00');
      return { name, kind: 'fixed', offset: signed };
    }
    if (!/^[A-Za-z_]+(?:[/+-][A-Za-z0-9_+-]+)*$/.test(text)) {
      throw new RangeError('Invalid time zone specified: ' + text);
    }
    const local = hostTimeZone();
    const canonical = text.split('/').map((piece) => piece.charAt(0).toUpperCase() + piece.slice(1)).join('/');
    return { name: lower === local.toLowerCase() ? local : canonical, kind: 'local' };
  }

  const dateTimeFormat = makeConstructor('DateTimeFormat', 0, (locales, options) =>
    initializeDateTimeFormat(locales, options, 'any', 'date'));
  const DateTimeFormat = dateTimeFormat.Constructor;
  function initializeDateTimeFormat(locales, options, required, defaults) {
    const locale = resolveLocale(locales);
    options = coerceOptions(options);
    getOption(options, 'localeMatcher', ['lookup', 'best fit'], 'best fit');
    const slot = { locale, calendar: 'gregory', numberingSystem: 'latn' };
    const hour12 = options === undefined || options.hour12 === undefined ? undefined : Boolean(options.hour12);
    let hourCycle = getOption(options, 'hourCycle', ['h11', 'h12', 'h23', 'h24'], undefined);
    if (hour12 !== undefined) hourCycle = hour12 ? 'h12' : 'h23';
    slot.timeZone = resolveTimeZone(options === undefined ? undefined : options.timeZone);
    slot.weekday = getOption(options, 'weekday', ['narrow', 'short', 'long'], undefined);
    slot.era = getOption(options, 'era', ['narrow', 'short', 'long'], undefined);
    slot.year = getOption(options, 'year', ['2-digit', 'numeric'], undefined);
    slot.month = getOption(options, 'month', ['2-digit', 'numeric', 'narrow', 'short', 'long'], undefined);
    slot.day = getOption(options, 'day', ['2-digit', 'numeric'], undefined);
    slot.dayPeriod = getOption(options, 'dayPeriod', ['narrow', 'short', 'long'], undefined);
    slot.hour = getOption(options, 'hour', ['2-digit', 'numeric'], undefined);
    slot.minute = getOption(options, 'minute', ['2-digit', 'numeric'], undefined);
    slot.second = getOption(options, 'second', ['2-digit', 'numeric'], undefined);
    slot.fractionalSecondDigits = getNumberOption(options, 'fractionalSecondDigits', 1, 3, undefined);
    slot.timeZoneName = getOption(options, 'timeZoneName', ['short', 'long', 'shortOffset', 'longOffset', 'shortGeneric', 'longGeneric'], undefined);
    getOption(options, 'formatMatcher', ['basic', 'best fit'], 'best fit');
    slot.dateStyle = getOption(options, 'dateStyle', ['full', 'long', 'medium', 'short'], undefined);
    slot.timeStyle = getOption(options, 'timeStyle', ['full', 'long', 'medium', 'short'], undefined);
    if (slot.dateStyle !== undefined || slot.timeStyle !== undefined) {
      for (const key of [...DATE_FIELDS, ...TIME_FIELDS, 'timeZoneName']) {
        if (slot[key] !== undefined) {
          throw new TypeError('Can\'t set option ' + key + ' when ' + (slot.dateStyle !== undefined ? 'dateStyle' : 'timeStyle') + ' is used');
        }
      }
      if (required === 'date' && slot.timeStyle !== undefined) throw new TypeError('Invalid option : timeStyle');
      if (required === 'time' && slot.dateStyle !== undefined) throw new TypeError('Invalid option : dateStyle');
      switch (slot.dateStyle) {
        case 'full': Object.assign(slot, { weekday: 'long', month: 'long', day: 'numeric', year: 'numeric' }); break;
        case 'long': Object.assign(slot, { month: 'long', day: 'numeric', year: 'numeric' }); break;
        case 'medium': Object.assign(slot, { month: 'short', day: 'numeric', year: 'numeric' }); break;
        case 'short': Object.assign(slot, { month: 'numeric', day: 'numeric', year: '2-digit' }); break;
        default: break;
      }
      switch (slot.timeStyle) {
        case 'full': Object.assign(slot, { hour: 'numeric', minute: '2-digit', second: '2-digit', timeZoneName: 'long' }); break;
        case 'long': Object.assign(slot, { hour: 'numeric', minute: '2-digit', second: '2-digit', timeZoneName: 'short' }); break;
        case 'medium': Object.assign(slot, { hour: 'numeric', minute: '2-digit', second: '2-digit' }); break;
        case 'short': Object.assign(slot, { hour: 'numeric', minute: '2-digit' }); break;
        default: break;
      }
    } else {
      let needDefaults = true;
      if (required === 'date' || required === 'any') {
        for (const key of ['weekday', 'year', 'month', 'day']) if (slot[key] !== undefined) needDefaults = false;
      }
      if (required === 'time' || required === 'any') {
        for (const key of ['dayPeriod', 'hour', 'minute', 'second', 'fractionalSecondDigits']) if (slot[key] !== undefined) needDefaults = false;
      }
      if (needDefaults && (defaults === 'date' || defaults === 'all')) {
        slot.year = 'numeric'; slot.month = 'numeric'; slot.day = 'numeric';
      }
      if (needDefaults && (defaults === 'time' || defaults === 'all')) {
        slot.hour = 'numeric'; slot.minute = 'numeric'; slot.second = 'numeric';
      }
    }
    if (slot.hour !== undefined) {
      slot.hourCycle = hourCycle || 'h12';
    }
    return slot;
  }
  function toTime(value) {
    let time;
    if (value === undefined) time = dateNow();
    else if (isObject(value) && value instanceof Date) time = apply(dateValue, value, []);
    else time = Number(value);
    if (time !== time || Math.abs(time) > 8.64e15) throw new RangeError('Invalid time value');
    return Math.trunc(time);
  }
  const apply = Reflect.apply;
  function fieldsOf(time, zone) {
    const date = new Date(time);
    if (zone.kind === 'utc' || zone.kind === 'fixed') {
      const shifted = zone.kind === 'fixed' ? new Date(time + zone.offset * 60000) : date;
      return {
        year: shifted.getUTCFullYear(), month: shifted.getUTCMonth(), day: shifted.getUTCDate(),
        weekday: shifted.getUTCDay(), hour: shifted.getUTCHours(), minute: shifted.getUTCMinutes(),
        second: shifted.getUTCSeconds(), ms: shifted.getUTCMilliseconds(),
        offset: zone.kind === 'fixed' ? zone.offset : 0,
      };
    }
    return {
      year: date.getFullYear(), month: date.getMonth(), day: date.getDate(), weekday: date.getDay(),
      hour: date.getHours(), minute: date.getMinutes(), second: date.getSeconds(), ms: date.getMilliseconds(),
      offset: -date.getTimezoneOffset(),
    };
  }
  function offsetText(offset, long) {
    if (offset === 0) return long ? 'GMT' : 'GMT';
    const sign = offset < 0 ? '-' : '+';
    const hours = Math.floor(Math.abs(offset) / 60);
    const minutes = Math.abs(offset) % 60;
    if (long) return 'GMT' + sign + pad(hours, 2) + ':' + pad(minutes, 2);
    return 'GMT' + sign + hours + (minutes ? ':' + pad(minutes, 2) : '');
  }
  function zoneNameText(slot, time, fields) {
    const style = slot.timeZoneName;
    const zone = slot.timeZone;
    if (zone.kind === 'utc') return style === 'long' || style === 'longGeneric' ? 'Coordinated Universal Time' : 'UTC';
    if (style === 'shortOffset') return offsetText(fields.offset, false);
    if (style === 'longOffset') return offsetText(fields.offset, true);
    if (zone.kind === 'local') {
      const abbreviation = zoneAbbreviation(time);
      if (style === 'short' && /^[A-Z]{2,5}$/.test(abbreviation)) return abbreviation;
    }
    return offsetText(fields.offset, style === 'long' || style === 'longGeneric');
  }
  function dateTimeParts(slot, time) {
    const f = fieldsOf(time, slot.timeZone);
    const parts = [];
    const literal = (value) => parts.push({ type: 'literal', value });
    const push = (type, value) => parts.push({ type, value });
    const textMonth = slot.month === 'long' || slot.month === 'short' || slot.month === 'narrow';
    const hasDate = slot.weekday !== undefined || slot.year !== undefined || slot.month !== undefined || slot.day !== undefined || slot.era !== undefined;
    const yearText = () => {
      if (slot.year === '2-digit') return pad(f.year % 100, 2);
      return String(f.year);
    };
    const dayText = () => (slot.day === '2-digit' ? pad(f.day, 2) : String(f.day));
    const monthText = () => {
      if (slot.month === 'long') return MONTHS[f.month];
      if (slot.month === 'short') return MONTHS[f.month].slice(0, 3);
      if (slot.month === 'narrow') return MONTHS[f.month][0];
      return slot.month === '2-digit' ? pad(f.month + 1, 2) : String(f.month + 1);
    };
    const weekdayText = () => {
      if (slot.weekday === 'long') return WEEKDAYS[f.weekday];
      if (slot.weekday === 'short') return WEEKDAYS[f.weekday].slice(0, 3);
      return WEEKDAYS[f.weekday][0];
    };
    if (hasDate) {
      if (textMonth) {
        if (slot.weekday !== undefined) {
          push('weekday', weekdayText());
          if (slot.month !== undefined || slot.day !== undefined || slot.year !== undefined) literal(', ');
        }
        push('month', monthText());
        if (slot.day !== undefined) {
          literal(' ');
          push('day', dayText());
        }
        if (slot.year !== undefined) {
          literal(slot.day !== undefined ? ', ' : ' ');
          push('year', yearText());
        }
      } else {
        if (slot.weekday !== undefined) {
          push('weekday', weekdayText());
          if (slot.month !== undefined || slot.day !== undefined || slot.year !== undefined) literal(', ');
        }
        const pieces = [];
        if (slot.month !== undefined) pieces.push(['month', monthText()]);
        if (slot.day !== undefined) pieces.push(['day', dayText()]);
        if (slot.year !== undefined) pieces.push(['year', yearText()]);
        pieces.forEach(([type, value], index) => {
          if (index > 0) literal('/');
          push(type, value);
        });
      }
      if (slot.era !== undefined) {
        const bc = f.year <= 0;
        literal(' ');
        push('era', slot.era === 'long' ? (bc ? 'Before Christ' : 'Anno Domini') : slot.era === 'narrow' ? (bc ? 'B' : 'A') : (bc ? 'BC' : 'AD'));
      }
    }
    const hasTime = slot.hour !== undefined || slot.minute !== undefined || slot.second !== undefined || slot.fractionalSecondDigits !== undefined || slot.dayPeriod !== undefined;
    if (hasTime) {
      if (hasDate) literal(slot.month === 'long' && slot.day !== undefined ? ' at ' : ', ');
      const cycle = slot.hourCycle;
      const twelve = cycle === 'h12' || cycle === 'h11';
      let first = true;
      const separator = () => { if (!first) literal(':'); first = false; };
      if (slot.hour !== undefined) {
        separator();
        let hour = f.hour;
        if (cycle === 'h12') hour = hour % 12 === 0 ? 12 : hour % 12;
        else if (cycle === 'h11') hour %= 12;
        else if (cycle === 'h24') hour = hour === 0 ? 24 : hour;
        const wide = slot.hour === '2-digit' || (!twelve && (slot.minute !== undefined || slot.hour === 'numeric'));
        push('hour', wide ? pad(hour, 2) : String(hour));
      }
      if (slot.minute !== undefined) {
        separator();
        push('minute', slot.hour !== undefined || slot.minute === '2-digit' ? pad(f.minute, 2) : String(f.minute));
      }
      if (slot.second !== undefined || slot.fractionalSecondDigits !== undefined) {
        if (slot.second !== undefined) {
          separator();
          push('second', slot.minute !== undefined || slot.second === '2-digit' ? pad(f.second, 2) : String(f.second));
        }
        if (slot.fractionalSecondDigits !== undefined) {
          if (slot.second !== undefined) literal('.');
          else separator();
          push('fractionalSecond', pad(f.ms, 3).slice(0, slot.fractionalSecondDigits));
        }
      }
      if (slot.hour !== undefined && twelve) {
        literal(' ');
        push('dayPeriod', f.hour < 12 ? 'AM' : 'PM');
      } else if (slot.dayPeriod !== undefined) {
        if (parts.length > 0) literal(' ');
        const hour = f.hour;
        const text = hour >= 6 && hour < 12 ? 'in the morning' : hour === 12 ? 'noon' : hour > 12 && hour < 18 ? 'in the afternoon' : hour >= 18 && hour < 21 ? 'in the evening' : 'at night';
        push('dayPeriod', text);
      }
    }
    if (slot.timeZoneName !== undefined) {
      if (parts.length > 0) literal(' ');
      push('timeZoneName', zoneNameText(slot, time, f));
    }
    if (parts.length === 0) {
      push('month', String(f.month + 1));
      literal('/');
      push('day', String(f.day));
      literal('/');
      push('year', String(f.year));
    }
    return parts;
  }
  function formatDate(slot, value) {
    return dateTimeParts(slot, toTime(value)).map((part) => part.value).join('');
  }
  install(DateTimeFormat.prototype, {
    formatToParts(date) {
      return dateTimeParts(dateTimeFormat.slotsOf(this, 'formatToParts'), toTime(date));
    },
    formatRange(start, end) {
      const slot = dateTimeFormat.slotsOf(this, 'formatRange');
      if (start === undefined || end === undefined) throw new TypeError('startDate and endDate are required');
      const from = formatDate(slot, start);
      const to = formatDate(slot, end);
      return from === to ? from : from + ' – ' + to;
    },
    formatRangeToParts(start, end) {
      const slot = dateTimeFormat.slotsOf(this, 'formatRangeToParts');
      if (start === undefined || end === undefined) throw new TypeError('startDate and endDate are required');
      const a = dateTimeParts(slot, toTime(start)).map((p) => ({ ...p, source: 'startRange' }));
      const b = dateTimeParts(slot, toTime(end)).map((p) => ({ ...p, source: 'endRange' }));
      return [...a, { type: 'literal', value: ' – ', source: 'shared' }, ...b];
    },
    resolvedOptions() {
      const slot = dateTimeFormat.slotsOf(this, 'resolvedOptions');
      const result = {
        locale: slot.locale, calendar: slot.calendar, numberingSystem: slot.numberingSystem,
        timeZone: slot.timeZone.name,
      };
      if (slot.hourCycle !== undefined) {
        result.hourCycle = slot.hourCycle;
        result.hour12 = slot.hourCycle === 'h12' || slot.hourCycle === 'h11';
      }
      for (const key of ['weekday', 'era', 'year', 'month', 'day', 'dayPeriod', 'hour', 'minute', 'second', 'fractionalSecondDigits', 'timeZoneName']) {
        if (slot[key] !== undefined) {
          let value = slot[key];
          if ((key === 'minute' || key === 'second') && slot.hour !== undefined && key === 'minute') value = '2-digit';
          if (key === 'second' && slot.minute !== undefined) value = '2-digit';
          if (key === 'hour' && slot.hourCycle === 'h23' && value === 'numeric') value = '2-digit';
          result[key] = value;
        }
      }
      if (slot.dateStyle !== undefined) result.dateStyle = slot.dateStyle;
      if (slot.timeStyle !== undefined) result.timeStyle = slot.timeStyle;
      return result;
    },
  });
  const boundDateFormats = new WeakMap();
  defineProperty(DateTimeFormat.prototype, 'format', {
    configurable: true,
    enumerable: false,
    get() {
      const slot = dateTimeFormat.slotsOf(this, 'format');
      let bound = boundDateFormats.get(this);
      if (bound === undefined) {
        bound = (date) => formatDate(slot, date);
        defineProperty(bound, 'name', { value: '', configurable: true });
        boundDateFormats.set(this, bound);
      }
      return bound;
    },
  });

  // ---- Collator ----------------------------------------------------------------------------
  const collator = makeConstructor('Collator', 0, (locales, options) => {
    const locale = resolveLocale(locales);
    options = coerceOptions(options);
    getOption(options, 'localeMatcher', ['lookup', 'best fit'], 'best fit');
    const slot = { locale };
    slot.usage = getOption(options, 'usage', ['sort', 'search'], 'sort');
    slot.sensitivity = getOption(options, 'sensitivity', ['base', 'accent', 'case', 'variant'], 'variant');
    slot.ignorePunctuation = options !== undefined && options.ignorePunctuation !== undefined ? Boolean(options.ignorePunctuation) : false;
    const numeric = options !== undefined && options.numeric !== undefined ? Boolean(options.numeric) : /-u(?:-[a-z0-9]+)*-kn(?:-true)?(?:-|$)/i.test(String(locales));
    slot.numeric = numeric;
    slot.caseFirst = getOption(options, 'caseFirst', ['upper', 'lower', 'false'], 'false');
    slot.collation = 'default';
    return slot;
  });
  const Collator = collator.Constructor;
  const COLLATION_CLASS = (character) => {
    if (/\s/.test(character)) return 0;
    if (/[0-9]/.test(character)) return 3;
    if (/\p{L}/u.test(character)) return 4;
    if (/\p{P}/u.test(character)) return 1;
    return 2;
  };
  // Canonical decomposition of the Latin-1 letters; enough to order accented letters next to
  // their base letters without a Unicode normalization table.
  const LATIN1_BASE = 'AAAAAA-CEEEEIIII-NOOOOO--UUUUY';
  const LATIN1_MARK = [0x300, 0x301, 0x302, 0x303, 0x308, 0x30a, 0, 0x327, 0x300, 0x301, 0x302, 0x308,
    0x300, 0x301, 0x302, 0x308, 0, 0x303, 0x300, 0x301, 0x302, 0x303, 0x308, 0, 0, 0x300, 0x301, 0x302,
    0x308, 0x301];
  function decompose(text) {
    let result = '';
    for (const character of String(text).normalize('NFD')) {
      const code = character.codePointAt(0);
      const lower = code >= 0xe0 && code <= 0xfd;
      const index = (lower ? code - 0x20 : code) - 0xc0;
      if (code === 0xff) {
        result += 'y\u0308';
      } else if (((code >= 0xc0 && code <= 0xdd) || lower) && LATIN1_BASE[index] !== '-') {
        const base = LATIN1_BASE[index];
        result += (lower ? base.toLowerCase() : base) + String.fromCharCode(LATIN1_MARK[index]);
      } else {
        result += character;
      }
    }
    return result;
  }
  function baseLetters(text) {
    return decompose(text).replace(/[̀-ͯ]/g, '');
  }
  function compareStrings(slot, a, b) {
    const normalize = (text) => (slot.ignorePunctuation ? text.replace(/[\s\p{P}]/gu, '') : text);
    a = normalize(String(a));
    b = normalize(String(b));
    // Primary: base letters, case-insensitively, with digit runs compared by value when asked.
    const keyA = baseLetters(a).toLowerCase();
    const keyB = baseLetters(b).toLowerCase();
    const primary = comparePrimary(slot, keyA, keyB);
    if (primary !== 0) return primary;
    if (slot.sensitivity === 'base') return 0;
    if (slot.sensitivity !== 'case') {
      const accentA = decompose(a).toLowerCase();
      const accentB = decompose(b).toLowerCase();
      if (accentA !== accentB) {
        const marksA = accentA.replace(/[^̀-ͯ]/g, '');
        const marksB = accentB.replace(/[^̀-ͯ]/g, '');
        if (marksA !== marksB) return marksA < marksB ? -1 : 1;
      }
    }
    if (slot.sensitivity === 'accent') return 0;
    // Tertiary: lower case sorts before upper case unless caseFirst says otherwise.
    const baseA = baseLetters(a);
    const baseB = baseLetters(b);
    for (let index = 0; index < Math.min(baseA.length, baseB.length); index++) {
      const x = baseA[index];
      const y = baseB[index];
      if (x === y) continue;
      const xUpper = x !== x.toLowerCase();
      const yUpper = y !== y.toLowerCase();
      if (xUpper !== yUpper) {
        const upperFirst = slot.caseFirst === 'upper';
        return xUpper === upperFirst ? -1 : 1;
      }
    }
    return 0;
  }
  function comparePrimary(slot, a, b) {
    let i = 0;
    let j = 0;
    while (i < a.length && j < b.length) {
      const x = a[i];
      const y = b[j];
      if (slot.numeric && /[0-9]/.test(x) && /[0-9]/.test(y)) {
        let endA = i;
        let endB = j;
        while (endA < a.length && /[0-9]/.test(a[endA])) endA++;
        while (endB < b.length && /[0-9]/.test(b[endB])) endB++;
        const left = a.slice(i, endA).replace(/^0+(?=\d)/, '');
        const right = b.slice(j, endB).replace(/^0+(?=\d)/, '');
        if (left.length !== right.length) return left.length < right.length ? -1 : 1;
        if (left !== right) return left < right ? -1 : 1;
        i = endA;
        j = endB;
        continue;
      }
      if (x !== y) {
        const classX = COLLATION_CLASS(x);
        const classY = COLLATION_CLASS(y);
        if (classX !== classY) return classX < classY ? -1 : 1;
        return x < y ? -1 : 1;
      }
      i++;
      j++;
    }
    if (i < a.length) return 1;
    if (j < b.length) return -1;
    return 0;
  }
  const boundCompares = new WeakMap();
  defineProperty(Collator.prototype, 'compare', {
    configurable: true,
    enumerable: false,
    get() {
      const slot = collator.slotsOf(this, 'compare');
      let bound = boundCompares.get(this);
      if (bound === undefined) {
        bound = (a, b) => compareStrings(slot, a, b);
        defineProperty(bound, 'name', { value: '', configurable: true });
        boundCompares.set(this, bound);
      }
      return bound;
    },
  });
  install(Collator.prototype, {
    resolvedOptions() {
      const slot = collator.slotsOf(this, 'resolvedOptions');
      return {
        locale: slot.locale, usage: slot.usage, sensitivity: slot.sensitivity,
        ignorePunctuation: slot.ignorePunctuation, collation: slot.collation,
        numeric: slot.numeric, caseFirst: slot.caseFirst,
      };
    },
  });

  // ---- PluralRules ---------------------------------------------------------------------------
  const pluralRules = makeConstructor('PluralRules', 0, (locales, options) => {
    const locale = resolveLocale(locales);
    options = coerceOptions(options);
    getOption(options, 'localeMatcher', ['lookup', 'best fit'], 'best fit');
    const slot = { locale };
    slot.type = getOption(options, 'type', ['cardinal', 'ordinal'], 'cardinal');
    const number = new NumberFormat('en', {
      minimumIntegerDigits: options === undefined ? undefined : options.minimumIntegerDigits,
      minimumFractionDigits: options === undefined ? undefined : options.minimumFractionDigits,
      maximumFractionDigits: options === undefined ? undefined : options.maximumFractionDigits,
      minimumSignificantDigits: options === undefined ? undefined : options.minimumSignificantDigits,
      maximumSignificantDigits: options === undefined ? undefined : options.maximumSignificantDigits,
      useGrouping: false,
    });
    slot.digits = number.resolvedOptions();
    slot.format = number;
    return slot;
  });
  const PluralRules = pluralRules.Constructor;
  function pluralCategory(slot, value) {
    const number = Number(value);
    if (!Number.isFinite(number)) return 'other';
    const text = slot.format.format(Math.abs(number));
    const [whole, fraction = ''] = text.split('.');
    if (slot.type === 'ordinal') {
      const n = Number(whole);
      const mod10 = n % 10;
      const mod100 = n % 100;
      if (fraction !== '') return 'other';
      if (mod10 === 1 && mod100 !== 11) return 'one';
      if (mod10 === 2 && mod100 !== 12) return 'two';
      if (mod10 === 3 && mod100 !== 13) return 'few';
      return 'other';
    }
    return whole === '1' && fraction === '' ? 'one' : 'other';
  }
  install(PluralRules.prototype, {
    select(value) {
      return pluralCategory(pluralRules.slotsOf(this, 'select'), value);
    },
    selectRange(start, end) {
      const slot = pluralRules.slotsOf(this, 'selectRange');
      if (start === undefined || end === undefined) throw new TypeError('start and end are required');
      return pluralCategory(slot, end);
    },
    resolvedOptions() {
      const slot = pluralRules.slotsOf(this, 'resolvedOptions');
      const digits = slot.digits;
      const result = { locale: slot.locale, type: slot.type };
      result.minimumIntegerDigits = digits.minimumIntegerDigits;
      if (digits.maximumSignificantDigits !== undefined) {
        result.minimumSignificantDigits = digits.minimumSignificantDigits;
        result.maximumSignificantDigits = digits.maximumSignificantDigits;
      } else {
        result.minimumFractionDigits = digits.minimumFractionDigits;
        result.maximumFractionDigits = digits.maximumFractionDigits;
      }
      result.pluralCategories = slot.type === 'ordinal' ? ['few', 'one', 'two', 'other'] : ['one', 'other'];
      result.roundingIncrement = 1;
      result.roundingMode = 'halfExpand';
      result.roundingPriority = 'auto';
      result.trailingZeroDisplay = 'auto';
      return result;
    },
  });

  // ---- ListFormat ------------------------------------------------------------------------------
  const listFormat = makeConstructor('ListFormat', 0, (locales, options) => {
    const locale = resolveLocale(locales);
    options = coerceOptions(options);
    getOption(options, 'localeMatcher', ['lookup', 'best fit'], 'best fit');
    return {
      locale,
      type: getOption(options, 'type', ['conjunction', 'disjunction', 'unit'], 'conjunction'),
      style: getOption(options, 'style', ['long', 'short', 'narrow'], 'long'),
    };
  });
  const ListFormat = listFormat.Constructor;
  function listParts(slot, list) {
    const items = [];
    if (list !== undefined) {
      for (const item of list) {
        if (typeof item !== 'string') throw new TypeError('Iterable yielded ' + String(item) + ' which is not a string');
        items.push(item);
      }
    }
    const word = slot.type === 'disjunction' ? 'or' : slot.type === 'unit' ? '' : (slot.style === 'long' ? 'and' : slot.style === 'short' ? '&' : '');
    const parts = [];
    items.forEach((item, index) => {
      if (index > 0) {
        const last = index === items.length - 1;
        let separator;
        if (slot.type === 'unit') separator = slot.style === 'narrow' ? ' ' : ', ';
        else if (last && word === '') separator = ', ';
        else if (last) separator = items.length === 2 ? ' ' + word + ' ' : ', ' + word + ' ';
        else separator = ', ';
        parts.push({ type: 'literal', value: separator });
      }
      parts.push({ type: 'element', value: item });
    });
    return parts;
  }
  install(ListFormat.prototype, {
    format(list) {
      return listParts(listFormat.slotsOf(this, 'format'), list).map((part) => part.value).join('');
    },
    formatToParts(list) {
      return listParts(listFormat.slotsOf(this, 'formatToParts'), list);
    },
    resolvedOptions() {
      const slot = listFormat.slotsOf(this, 'resolvedOptions');
      return { locale: slot.locale, type: slot.type, style: slot.style };
    },
  });

  // ---- RelativeTimeFormat --------------------------------------------------------------------------
  const relativeTimeFormat = makeConstructor('RelativeTimeFormat', 0, (locales, options) => {
    const locale = resolveLocale(locales);
    options = coerceOptions(options);
    getOption(options, 'localeMatcher', ['lookup', 'best fit'], 'best fit');
    return {
      locale,
      style: getOption(options, 'style', ['long', 'short', 'narrow'], 'long'),
      numeric: getOption(options, 'numeric', ['always', 'auto'], 'always'),
      numberFormat: numberFormat.slotsOf(new NumberFormat('en'), 'format'),
      numberingSystem: 'latn',
    };
  });
  const RelativeTimeFormat = relativeTimeFormat.Constructor;
  const RELATIVE_UNITS = ['second', 'minute', 'hour', 'day', 'week', 'month', 'quarter', 'year'];
  const RELATIVE_SHORT = { second: 'sec.', minute: 'min.', hour: 'hr.', day: 'day', week: 'wk.', month: 'mo.', quarter: 'qtr.', year: 'yr.' };
  const RELATIVE_AUTO = {
    day: { '-1': 'yesterday', 0: 'today', 1: 'tomorrow' },
    year: { '-1': 'last year', 0: 'this year', 1: 'next year' },
    month: { '-1': 'last month', 0: 'this month', 1: 'next month' },
    week: { '-1': 'last week', 0: 'this week', 1: 'next week' },
    quarter: { '-1': 'last quarter', 0: 'this quarter', 1: 'next quarter' },
    hour: { 0: 'this hour' }, minute: { 0: 'this minute' }, second: { 0: 'now' },
  };
  function relativeParts(slot, value, unit) {
    value = Number(value);
    if (!Number.isFinite(value)) throw new RangeError('Value need to be finite number for Intl.RelativeTimeFormat.prototype.format()');
    unit = String(unit);
    const singular = unit.endsWith('s') ? unit.slice(0, -1) : unit;
    if (!RELATIVE_UNITS.includes(singular) || (unit !== singular && unit !== singular + 's')) {
      throw new RangeError('Invalid unit argument for format() \'' + unit + '\'');
    }
    if (slot.numeric === 'auto') {
      const table = RELATIVE_AUTO[singular];
      const key = Object.is(value, -0) ? '0' : String(value);
      if (table !== undefined && Object.prototype.hasOwnProperty.call(table, key)) {
        return [{ type: 'literal', value: table[key] }];
      }
    }
    const magnitude = Math.abs(value);
    const number = numberParts(slot.numberFormat, magnitude).map((part) => ({ ...part, unit: singular }));
    const plural = !(magnitude === 1);
    const name = slot.style === 'long' ? singular + (plural ? 's' : '') : RELATIVE_SHORT[singular] + (slot.style !== 'long' && plural && singular === 'day' ? 's' : '');
    const past = value < 0 || Object.is(value, -0);
    return past
      ? [...number, { type: 'literal', value: ' ' + name + ' ago' }]
      : [{ type: 'literal', value: 'in ' }, ...number, { type: 'literal', value: ' ' + name }];
  }
  install(RelativeTimeFormat.prototype, {
    format(value, unit) {
      return relativeParts(relativeTimeFormat.slotsOf(this, 'format'), value, unit).map((part) => part.value).join('');
    },
    formatToParts(value, unit) {
      return relativeParts(relativeTimeFormat.slotsOf(this, 'formatToParts'), value, unit);
    },
    resolvedOptions() {
      const slot = relativeTimeFormat.slotsOf(this, 'resolvedOptions');
      return { locale: slot.locale, style: slot.style, numeric: slot.numeric, numberingSystem: slot.numberingSystem };
    },
  });

  // ---- Segmenter ---------------------------------------------------------------------------------------
  const segmenter = makeConstructor('Segmenter', 0, (locales, options) => {
    const locale = resolveLocale(locales);
    options = coerceOptions(options);
    getOption(options, 'localeMatcher', ['lookup', 'best fit'], 'best fit');
    return { locale, granularity: getOption(options, 'granularity', ['grapheme', 'word', 'sentence'], 'grapheme') };
  });
  const Segmenter = segmenter.Constructor;
  function segmentsOf(slot, input) {
    const text = String(input);
    const pieces = [];
    if (slot.granularity === 'grapheme') {
      const pattern = /(?:\r\n|\P{M}[\p{M}‍️\u{1f3fb}-\u{1f3ff}]*(?:‍\P{M}[\p{M}️\u{1f3fb}-\u{1f3ff}]*)*|\p{M}+)/gsu;
      for (const match of text.matchAll(pattern)) pieces.push({ segment: match[0], index: match.index });
    } else if (slot.granularity === 'word') {
      const pattern = /[\p{L}\p{N}_']+(?:[.,][\p{N}]+)*|\s+|[^\p{L}\p{N}_\s]/gu;
      for (const match of text.matchAll(pattern)) {
        pieces.push({ segment: match[0], index: match.index, isWordLike: /[\p{L}\p{N}]/u.test(match[0]) });
      }
    } else {
      const pattern = /[^.!?]*[.!?]+[\s]*|[^.!?]+$/gsu;
      for (const match of text.matchAll(pattern)) pieces.push({ segment: match[0], index: match.index });
    }
    return pieces.map((piece) => ({ ...piece, input: text }));
  }
  const segmentsPrototype = {};
  install(segmentsPrototype, {
    containing(index) {
      const number = Math.trunc(Number(index)) || 0;
      return this.__pieces.find((piece) => number >= piece.index && number < piece.index + piece.segment.length);
    },
    [Symbol.iterator]() {
      return this.__pieces[Symbol.iterator]();
    },
  });
  install(Segmenter.prototype, {
    segment(input) {
      const slot = segmenter.slotsOf(this, 'segment');
      const result = Object.create(segmentsPrototype);
      defineProperty(result, '__pieces', { value: segmentsOf(slot, input), enumerable: false });
      return result;
    },
    resolvedOptions() {
      const slot = segmenter.slotsOf(this, 'resolvedOptions');
      return { locale: slot.locale, granularity: slot.granularity };
    },
  });

  // ---- Locale ----------------------------------------------------------------------------------------------
  class Locale {
    constructor(tagValue, options) {
      if (new.target === undefined) throw new TypeError("Constructor Intl.Locale requires 'new'");
      if (typeof tagValue !== 'string' && !isObject(tagValue)) throw new TypeError('First argument to Intl.Locale constructor can\'t be empty or missing');
      let text = isObject(tagValue) && localeSlots.has(tagValue) ? localeSlots.get(tagValue).tag : String(tagValue);
      text = canonicalizeTag(text);
      const parts = text.split('-');
      const slot = { tag: text, language: parts[0] };
      for (const part of parts.slice(1)) {
        if (part.length === 4 && /^[A-Z][a-z]+$/.test(part) && slot.script === undefined) slot.script = part;
        else if (/^(?:[A-Z]{2}|[0-9]{3})$/.test(part) && slot.region === undefined) slot.region = part;
      }
      if (options !== undefined && options !== null) {
        for (const key of ['language', 'script', 'region']) {
          if (options[key] !== undefined) slot[key] = String(options[key]);
        }
        slot.tag = [slot.language, slot.script, slot.region].filter(Boolean).join('-');
      }
      localeSlots.set(this, slot);
    }
    get language() { return localeSlots.get(this).language; }
    get script() { return localeSlots.get(this).script; }
    get region() { return localeSlots.get(this).region; }
    get baseName() {
      const slot = localeSlots.get(this);
      return [slot.language, slot.script, slot.region].filter(Boolean).join('-');
    }
    maximize() { return this; }
    minimize() { return this; }
    toString() { return localeSlots.get(this).tag; }
  }
  tag(Locale.prototype, 'Intl.Locale');

  // ---- The Intl object -------------------------------------------------------------------------------------------
  const Intl = {};
  install(Intl, {
    getCanonicalLocales(locales) {
      return canonicalizeLocaleList(locales);
    },
    supportedValuesOf(key) {
      const lists = {
        calendar: ['gregory'], collation: ['default'], currency: Object.keys(CURRENCY_SYMBOLS).sort(),
        numberingSystem: ['latn'], timeZone: ['UTC'],
        unit: Object.keys(UNITS).sort(),
      };
      const list = lists[String(key)];
      if (list === undefined) throw new RangeError('Invalid key : ' + String(key));
      return list.slice();
    },
    NumberFormat, DateTimeFormat, Collator, PluralRules, ListFormat, RelativeTimeFormat, Segmenter, Locale,
  });
  tag(Intl, 'Intl');
  defineGlobal('Intl', Intl);

  // ---- Locale-sensitive methods of the other builtins -------------------------------------------------------------
  const defaultNumberFormat = new NumberFormat();
  const numberSlot = (locales, options) => (locales === undefined && options === undefined
    ? undefined : new NumberFormat(locales, options));
  const numberValueOf = Number.prototype.valueOf;
  const bigintValueOf = BigInt.prototype.valueOf;
  // The locale arguments are read from `args` so that each method keeps its specified length.
  install(Number.prototype, {
    toLocaleString(...args) {
      const value = apply(numberValueOf, this, []);
      return (numberSlot(args[0], args[1]) || defaultNumberFormat).format(value);
    },
  });
  install(BigInt.prototype, {
    toLocaleString(...args) {
      const value = apply(bigintValueOf, this, []);
      return (numberSlot(args[0], args[1]) || defaultNumberFormat).format(value);
    },
  });
  const dateMethod = (name, required, defaults) => {
    install(DatePrototype, {
      [name](...args) {
        const time = apply(dateValue, this, []);
        if (time !== time) return 'Invalid Date';
        const slot = initializeDateTimeFormat(args[0], args[1], required, defaults);
        return formatDate(slot, time);
      },
    });
  };
  dateMethod('toLocaleString', 'any', 'all');
  dateMethod('toLocaleDateString', 'date', 'date');
  dateMethod('toLocaleTimeString', 'time', 'time');
  install(Array.prototype, {
    toLocaleString(...args) {
      if (this === undefined || this === null) {
        throw new TypeError('Array.prototype.toLocaleString called on null or undefined');
      }
      const array = Object(this);
      const length = Math.min(Math.max(Math.trunc(+array.length) || 0, 0), 2 ** 53 - 1);
      let result = '';
      for (let index = 0; index < length; index++) {
        if (index > 0) result += ',';
        const element = array[index];
        if (element !== undefined && element !== null) {
          result += String(element.toLocaleString(args[0], args[1]));
        }
      }
      return result;
    },
  });
  const defaultCollator = new Collator();
  install(String.prototype, {
    localeCompare(that, ...rest) {
      if (this === undefined || this === null) throw new TypeError('String.prototype.localeCompare called on null or undefined');
      const instance = rest[0] === undefined && rest[1] === undefined ? defaultCollator : new Collator(rest[0], rest[1]);
      return instance.compare(String(this), String(that));
    },
  });
})();
