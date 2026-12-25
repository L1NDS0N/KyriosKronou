// CronParser.js - Cron Expression Parser
class CronParser {
  constructor() {
    this.compiled = new Map();
    this.validRanges = {
      minute: { min: 0, max: 59 },
      hour: { min: 0, max: 23 },
      dayOfMonth: { min: 1, max: 31 },
      month: { min: 1, max: 12 },
      dayOfWeek: { min: 0, max: 7 }
    };

    this.monthNames = {
      jan: 1, feb: 2, mar: 3, apr: 4, may: 5, jun: 6,
      jul: 7, aug: 8, sep: 9, oct: 10, nov: 11, dec: 12
    };

    this.dayNames = {
      sun: 0, mon: 1, tue: 2, wed: 3, thu: 4, fri: 5, sat: 6
    };
  }

  validate(expression) {
    if (!expression || typeof expression !== 'string') return false;
    const parts = expression.trim().split(/\s+/);
    if (parts.length !== 5) return false;

    const fields = ['minute', 'hour', 'dayOfMonth', 'month', 'dayOfWeek'];
    for (let i = 0; i < 5; i++) {
      const range = this.validRanges[fields[i]];
      if (!this.validateField(parts[i], range.min, range.max)) return false;
    }
    return true;
  }

  validateField(value, min, max) {
    return this.expandField(value, min, max) !== null;
  }

  /**
   * Values a field fires on, or null when it is not valid.
   *
   * validate() and the matcher used to read the field separately, and accepted
   * more than they could run: "7", "mon" and "1-3,5" were saved as valid and
   * never fired on Sunday, on Monday or on the 5. One reading for both.
   */
  expandField(value, min, max) {
    if (!value) return null;
    const values = new Set();

    // The list comes first: "1-3,5" is a list that contains a range.
    for (const item of value.split(',')) {
      const [base, stepText] = item.trim().split('/');
      const step = stepText === undefined ? 1 : parseInt(stepText, 10);
      if (isNaN(step) || step < 1) return null;

      if (base === '*') {
        // Counts from zero, not from the start of the field: "*/2" in the day
        // field is the even days. Kept, so no schedule in use changes time.
        for (let v = min; v <= max; v++) if (v % step === 0) values.add(v);
        continue;
      }

      const [startText, endText] = base.split('-');
      const start = this.parseValue(startText, min, max);
      let end = start;
      if (endText !== undefined) end = this.parseValue(endText, min, max);
      else if (stepText !== undefined) end = max;
      if (start < min || end > max || start > end) return null;
      for (let v = start; v <= end; v += step) values.add(v);
    }
    return values;
  }

  parseValue(value, min, max) {
    if (!value) return -1;
    const trimmed = value.trim().toLowerCase();

    // Month name
    if (this.monthNames[trimmed] !== undefined) {
      return this.monthNames[trimmed];
    }

    // Day name
    if (this.dayNames[trimmed] !== undefined) {
      return this.dayNames[trimmed];
    }

    const num = parseInt(trimmed, 10);
    if (isNaN(num)) return -1;
    if (num < min || num > max) return -1;
    return num;
  }

  matchesField(currentValue, fieldExpression, min, max) {
    const values = this.expandField(fieldExpression, min, max);
    return values !== null && values.has(currentValue);
  }

  /** The five sets of an expression. Cached: a year of minutes asks for the same one. */
  compile(expression) {
    const cached = this.compiled.get(expression);
    if (cached !== undefined) return cached;

    const parts = expression.trim().split(/\s+/);
    let sets = null;
    if (parts.length === 5) {
      sets = Object.values(this.validRanges).map(({ min, max }, i) => this.expandField(parts[i], min, max));
      if (sets.includes(null)) sets = null;
      // Sunday is 0 and 7; Date.getDay() only returns 0.
      else if (sets[4].has(7)) sets[4].add(0);
    }
    if (this.compiled.size > 500) this.compiled.clear();
    this.compiled.set(expression, sets);
    return sets;
  }

  /**
   * The same schedule in the only forms the PowerShell wrappers understand:
   * "*", "*" + "/n" or a list of numbers.
   */
  toWrapperFields(expression) {
    const parts = expression.trim().split(/\s+/);
    const sets = this.compile(expression);
    if (!sets) return parts;
    return parts.map((part, i) => (/^\*(\/\d+)?$/.test(part)
      ? part
      : [...sets[i]].filter(v => !(i === 4 && v === 7)).sort((a, b) => a - b).join(',')));
  }

  shouldRunAt(expression, date) {
    const sets = this.compile(expression);
    if (!sets) return false;
    const values = [
      date.getMinutes(),
      date.getHours(),
      date.getDate(),
      date.getMonth() + 1,
      date.getDay()
    ];
    return sets.every((set, i) => set.has(values[i]));
  }

  shouldRunNow(expression) {
    return this.shouldRunAt(expression, new Date());
  }

  getNextRunTime(expression, after) {
    if (!after) after = new Date();
    let candidate = new Date(after);
    candidate.setSeconds(0);
    candidate.setMilliseconds(0);
    candidate.setMinutes(candidate.getMinutes() + 1);

    // Search up to 2 years ahead
    const maxIterations = 365 * 24 * 60;
    for (let i = 0; i < maxIterations; i++) {
      if (this.shouldRunAt(expression, candidate)) {
        return candidate;
      }
      candidate.setMinutes(candidate.getMinutes() + 1);
    }
    return null;
  }

  getDescription(expression) {
    if (!this.validate(expression)) return 'Invalid expression';

    const parts = expression.trim().split(/\s+/);
    const [min, hour, dom, month, dow] = parts;

    if (min === '*' && hour === '*') return 'Every minute';
    if (min.startsWith('*/')) return `Every ${min.replace('*/', '')} minutes`;
    if (hour.startsWith('*/')) return `Every ${hour.replace('*/', '')} hours`;

    let desc;
    if (hour === '*') desc = `Every hour at minute ${min}`;
    else if (min === '*') desc = `Every minute of hour ${hour}`;
    else desc = `At ${hour.padStart(2, '0')}:${min.padStart(2, '0')}`;

    if (dom !== '*' && month !== '*') desc += `, day ${dom} of month ${month}`;
    else if (dom !== '*') desc += `, day ${dom}`;
    else if (month !== '*') desc += ` in month ${month}`;

    if (dow !== '*') {
      const dayNames = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
      desc += `, ${dow.includes('/') ? dow : dow.replace(/\d+/g, n => dayNames[n % 7])}`;
    } else if (dom === '*' && hour !== '*') {
      desc += ' daily';
    }

    return desc;
  }
}

module.exports = CronParser;
