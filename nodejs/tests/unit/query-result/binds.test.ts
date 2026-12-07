import { describe, it, expect, vi } from 'vitest';
import { CoreQueryBindingFormat } from '../../../src/core/index.js';
import {
  buildBindsMap,
  buildBindsCsv,
  prepareBindings,
  type Binds,
  type InsertBinds,
} from '../../../src/query-result/binds.js';

describe('buildBindsMap', () => {
  it('should infer the logical type per column of a single row', () => {
    expect(buildBindsMap([true, 42, 3.14, 'x', null])).toEqual({
      '1': { type: 'BOOLEAN', value: 'true' },
      '2': { type: 'FIXED', value: '42' },
      '3': { type: 'REAL', value: '3.14' },
      '4': { type: 'TEXT', value: 'x' },
      '5': { type: 'TEXT', value: null },
    });
  });

  it('should serialize objects and arrays as VARIANT JSON', () => {
    const binds = [{ a: 1 }, [1, 2]] as unknown as Binds;
    expect(buildBindsMap(binds)).toEqual({
      '1': { type: 'VARIANT', value: '{"a":1}' },
      '2': { type: 'VARIANT', value: '[1,2]' },
    });
  });

  it('should bind a Date as TEXT with its UTC ISO string', () => {
    expect(buildBindsMap([new Date('2021-01-01T02:00:00.000+02:00')])).toEqual({
      '1': { type: 'TEXT', value: '2021-01-01T00:00:00.000Z' },
    });
    expect(
      buildBindsMap([
        [new Date('2021-01-01T00:00:00.000Z')],
        [new Date('2021-06-15T12:30:00.000Z')],
      ]),
    ).toEqual({
      '1': { type: 'TEXT', value: ['2021-01-01T00:00:00.000Z', '2021-06-15T12:30:00.000Z'] },
    });
  });

  it('should transpose multi-row binds into a per-column value array', () => {
    expect(
      buildBindsMap([
        [1, 'a'],
        [2, 'b'],
        [3, 'c'],
      ]),
    ).toEqual({
      '1': { type: 'FIXED', value: ['1', '2', '3'] },
      '2': { type: 'TEXT', value: ['a', 'b', 'c'] },
    });
  });

  it('should infer the column type from the first row of multi-row binds', () => {
    expect(buildBindsMap([[1.5], [2]])).toEqual({
      '1': { type: 'REAL', value: ['1.5', '2'] },
    });
  });

  it('should keep null as null in every position rather than the string "null"', () => {
    expect(buildBindsMap([null])).toEqual({
      '1': { type: 'TEXT', value: null },
    });
    expect(
      buildBindsMap([
        [1, null],
        [2, 'x'],
      ]),
    ).toEqual({
      '1': { type: 'FIXED', value: ['1', '2'] },
      '2': { type: 'TEXT', value: [null, 'x'] },
    });
  });
});

describe('buildBindsCsv', () => {
  it('should serialize rows row-major with a trailing newline', () => {
    expect(
      buildBindsCsv([
        [1, 'a'],
        [2, 'b'],
      ]),
    ).toBe('1,a\n2,b\n');
  });

  it('should render null as a bare empty field and empty string as quoted', () => {
    const binds = [[null, '']] as unknown as InsertBinds;
    expect(buildBindsCsv(binds)).toBe(',""\n');
  });

  it('should render an empty array as an empty string, not "[]"', () => {
    const binds = [[[]]] as unknown as InsertBinds;
    expect(buildBindsCsv(binds)).toBe('""\n');
  });

  it('should quote fields containing comma, quote, backslash, newline, or tab', () => {
    const binds = [['a,b', 'c"d', 'e\\f', 'g\nh', 'i\tj']] as unknown as InsertBinds;
    expect(buildBindsCsv(binds)).toBe('"a,b","c""d","e\\f","g\nh","i\tj"\n');
  });

  it('should serialize a non-empty object via JSON.stringify', () => {
    const binds = [[{ a: 1 }]] as unknown as InsertBinds;
    expect(buildBindsCsv(binds)).toBe('"{""a"":1}"\n');
  });

  it('should serialize a Date as its unquoted UTC ISO string', () => {
    expect(buildBindsCsv([[new Date('2021-01-01T02:00:00.000+02:00')]])).toBe(
      '2021-01-01T00:00:00.000Z\n',
    );
  });
});

describe('prepareBindings', () => {
  it('should upload multi-row binds as CSV when the bound-value count exceeds the threshold', () => {
    const binds: InsertBinds = [
      [1, 2],
      [3, 4],
    ];
    const { bindings, buildFallbackInlineBindings } = prepareBindings(() => 3, binds);
    expect(bindings).toStrictEqual({ format: CoreQueryBindingFormat.Csv, data: '1,2\n3,4\n' });
    expect(buildFallbackInlineBindings!()).toBe(JSON.stringify(buildBindsMap(binds)));
  });

  it('should send multi-row binds inline when the count equals the threshold', () => {
    const binds: InsertBinds = [
      [1, 2],
      [3, 4],
    ];
    expect(prepareBindings(() => 4, binds)).toStrictEqual({
      bindings: { format: CoreQueryBindingFormat.Json, data: JSON.stringify(buildBindsMap(binds)) },
    });
  });

  it('should send single-row binds inline without reading the threshold', () => {
    const getThreshold = vi.fn(() => 0);
    expect(prepareBindings(getThreshold, ['a', 'b'])).toStrictEqual({
      bindings: {
        format: CoreQueryBindingFormat.Json,
        data: JSON.stringify(buildBindsMap(['a', 'b'])),
      },
    });
    expect(getThreshold).not.toHaveBeenCalled();
  });

  it.each([
    { name: 'missing', binds: undefined },
    { name: 'empty', binds: [] },
  ])('should return no bindings for $name binds without reading the threshold', ({ binds }) => {
    const getThreshold = vi.fn(() => 0);
    expect(prepareBindings(getThreshold, binds)).toStrictEqual({});
    expect(getThreshold).not.toHaveBeenCalled();
  });
});
