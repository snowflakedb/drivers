import type newSnowflakeSdk from 'snowflake-sdk';
import type oldSnowflakeSdk from 'snowflake-sdk-old';
import { describe, expectTypeOf, it } from 'vitest';

// These tests compare the public types of the new driver with the old driver. They fail when:
// - the public API changes by accident.
// - a type stops accepting what the old driver's type accepted.
//
// The type helpers here are hard to read, and many public types have no test yet.
// The file needs a refactor and more tests.

// A user fake: a plain object with only the public members, and no class behind it.
type PlainObjectOf<T> = { [K in keyof T]: T[K] };

// Options in both drivers where the new type rejects a value the old type accepts.
// Compatible options map to `never`, so only incompatible names remain in the union.
type IncompatibleOptions<Old, New> = {
  [K in keyof Old & keyof New]: Exclude<Old[K], undefined> extends Exclude<New[K], undefined>
    ? never
    : K;
}[keyof Old & keyof New];

// Two-way `extends` treats `any` as equal to every type.
// This check uses the strict TypeScript identity rule, so `any` only equals `any`.
// Keep both function types inline. If they go into a type alias, `any` matches every type again.
type IsEqual<A, B> =
  (<T>() => T extends A ? 1 : 2) extends <T>() => T extends B ? 1 : 2 ? true : false;

// Members in both types whose type is not exactly the same.
type ChangedMembers<Old, New> = {
  [K in keyof Old & keyof New]: IsEqual<Old[K], New[K]> extends true ? never : K;
}[keyof Old & keyof New];

describe('ConfigureOptions', () => {
  type OldOptions = oldSnowflakeSdk.ConfigureOptions;
  type NewOptions = newSnowflakeSdk.ConfigureOptions;

  it('should keep every old driver option except the removed ones', () => {
    expectTypeOf<Exclude<keyof OldOptions, keyof NewOptions>>().toEqualTypeOf<
      // OCSP checks are removed, CRL checks replace them.
      | 'disableOCSPChecks'
      // OCSP checks are removed, CRL checks replace them.
      | 'ocspFailOpen'
      // BD#161
      | 'enableExperimentalMultipartUploads'
      // TODO: No behavior difference describes this removal yet.
      | 'keepAlive'
    >();
  });

  it('should add only the listed options', () => {
    expectTypeOf<Exclude<keyof NewOptions, keyof OldOptions>>().toEqualTypeOf<never>();
  });

  it('should accept every value of a shared option that the old driver accepted', () => {
    expectTypeOf<IncompatibleOptions<OldOptions, NewOptions>>().toEqualTypeOf<
      // BD#165
      | 'customCredentialManager'
      // BD#162
      | 'xmlParserConfig'
      // BD#192
      | 'additionalLogToConsole'
    >();
  });
});

describe('Connection', () => {
  type Connection = newSnowflakeSdk.Connection;

  it('should accept a plain object with the same members', () => {
    expectTypeOf<PlainObjectOf<Connection>>().toExtend<Connection>();
  });

  it('should keep every old driver member except the removed ones', () => {
    expectTypeOf<Exclude<keyof oldSnowflakeSdk.Connection, keyof Connection>>().toEqualTypeOf<
      // BD#158
      | 'getServiceName'
      // OCSP checks are removed, CRL checks replace them.
      | 'setupOcspPrivateLink'
    >();
  });
});

describe('ConnectionOptions', () => {
  type OldOptions = oldSnowflakeSdk.ConnectionOptions;
  type NewOptions = newSnowflakeSdk.ConnectionOptions;

  it('should keep every old driver option except the removed ones', () => {
    expectTypeOf<Exclude<keyof OldOptions, keyof NewOptions>>().toEqualTypeOf<
      // BD#159
      | 'clientConfigFile'
      // BD#117
      | 'clientRequestMFAToken'
      // BD#121
      | 'credentialCacheDir'
      // BD#63
      | 'disableConsoleLogin'
      // BD#176
      | 'forceStageBindError'
      // BD#181
      | 'gcsUseDownscopedCredential'
      // BD#179
      | 'includeRetryReason'
      // BD#177
      | 'oauthChallengeMethod'
      // BD#141
      | 'oauthHttpAllowed'
      // BD#160
      | 'region'
      // BD#158
      | 'serviceName'
      // BD#90
      | 'sfRetryMaxLoginRetries'
      // OCSP checks are removed, CRL checks replace them.
      | 'useConnectionConfigProxyForOCSP'
      // BD#178
      | 'validateDefaultParameters'
    >();
  });

  it('should add only the listed options', () => {
    expectTypeOf<Exclude<keyof NewOptions, keyof OldOptions>>().toEqualTypeOf<
      // BD#103
      | 'connectionName'
      // BD#154
      | 'jwtTimeout'
      // BD#64
      | 'port'
      // BD#64
      | 'protocol'
      // BD#166
      | 'proxy'
      // BD#193
      | 'sessionParameters'
    >();
  });

  it('should accept every value of a shared option that the old driver accepted', () => {
    expectTypeOf<IncompatibleOptions<OldOptions, NewOptions>>().toEqualTypeOf<never>();
  });
});

describe('RowStatement', () => {
  type RowStatement = newSnowflakeSdk.RowStatement;

  it('should accept a plain object with the same members', () => {
    expectTypeOf<PlainObjectOf<RowStatement>>().toExtend<RowStatement>();
  });

  it('should keep every old driver member except the removed ones', () => {
    expectTypeOf<Exclude<keyof oldSnowflakeSdk.RowStatement, keyof RowStatement>>().toEqualTypeOf<
      // BD#157
      | 'getStatementId'
      // BD#173
      | 'fetchRows'
    >();
  });
});

describe('StatementOption', () => {
  type OldOptions = oldSnowflakeSdk.StatementOption;
  type NewOptions = newSnowflakeSdk.StatementOption;

  it('should keep every old driver option except the removed ones', () => {
    expectTypeOf<Exclude<keyof OldOptions, keyof NewOptions>>().toEqualTypeOf<
      // BD#156
      | 'excludeGuid'
      // BD#156
      | 'queryId'
    >();
  });

  it('should add only the listed options', () => {
    expectTypeOf<Exclude<keyof NewOptions, keyof OldOptions>>().toEqualTypeOf<never>();
  });

  it('should accept every value of a shared option that the old driver accepted', () => {
    // The statement passed to `complete` has neither getStatementId() (BD#157)
    // nor fetchRows() (BD#173).
    expectTypeOf<IncompatibleOptions<OldOptions, NewOptions>>().toEqualTypeOf<'complete'>();
  });
});

describe('StreamOptions', () => {
  type OldOptions = oldSnowflakeSdk.StreamOptions;
  type NewOptions = newSnowflakeSdk.StreamOptions;

  it('should keep every old driver option except the removed ones', () => {
    // BD#173
    expectTypeOf<Exclude<keyof OldOptions, keyof NewOptions>>().toEqualTypeOf<'each'>();
  });

  it('should add only the listed options', () => {
    expectTypeOf<Exclude<keyof NewOptions, keyof OldOptions>>().toEqualTypeOf<never>();
  });

  it('should accept every value of a shared option that the old driver accepted', () => {
    expectTypeOf<IncompatibleOptions<OldOptions, NewOptions>>().toEqualTypeOf<never>();
  });
});

describe('Column', () => {
  type Column = newSnowflakeSdk.Column;

  it('should accept a plain object with the same members', () => {
    expectTypeOf<PlainObjectOf<Column>>().toExtend<Column>();
  });

  it('should keep every old driver member', () => {
    expectTypeOf<Exclude<keyof oldSnowflakeSdk.Column, keyof Column>>().toEqualTypeOf<never>();
  });
});

describe('ErrorCode', () => {
  type OldErrorCode = typeof oldSnowflakeSdk.ErrorCode;
  type NewErrorCode = typeof newSnowflakeSdk.ErrorCode;
  // Numeric enums also have a number index signature, for the reverse mapping.
  type MemberNames<E> = Exclude<keyof E, number>;

  it('should keep the old driver value of every code', () => {
    // Members of two different enums never match each other, so the values are compared as text.
    expectTypeOf<{ [K in MemberNames<NewErrorCode>]: `${NewErrorCode[K]}` }>().toEqualTypeOf<{
      [K in MemberNames<NewErrorCode>]: `${OldErrorCode[K & keyof OldErrorCode]}`;
    }>();
  });
});

describe('SnowflakeError', () => {
  type OldError = oldSnowflakeSdk.SnowflakeError;
  type NewError = newSnowflakeSdk.SnowflakeError;

  it('should keep every old driver member except the removed ones', () => {
    expectTypeOf<Exclude<keyof OldError, keyof NewError>>().toEqualTypeOf<
      // BD#185
      'data' | 'responseBody' | 'externalize'
    >();
  });

  it('should keep the old driver type of every shared member except the changed ones', () => {
    expectTypeOf<ChangedMembers<OldError, NewError>>().toEqualTypeOf<
      // Errors from Snowflake have string codes such as '002003', which the old type left out.
      // The ErrorCode members match the old values, but the two enums are different types.
      // TODO: No behavior difference describes this change yet.
      | 'code'
      // BD#46
      | 'response'
    >();
  });
});
