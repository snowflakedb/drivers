import { getFips } from 'node:crypto';
import type * as CoreBinary from './binary-types.generated.js';
import { getLibcDetails } from './libc_details.js';

interface PackageJson {
  name: string;
  version: string;
}

interface CorePackage {
  binary: typeof CoreBinary;
  packageJson: PackageJson;
}

// Every `require` below MUST use a string literal: bundlers can only trace
// (and thus include) native dependencies when the specifier is statically
// analyzable. Do not refactor these into a computed name.
function getCore(): CorePackage {
  const { platform, arch } = process;

  switch (platform) {
    case 'darwin':
      switch (arch) {
        case 'arm64':
          return {
            binary: require('@snowflake/sdk-core-darwin-arm64'),
            packageJson: require('@snowflake/sdk-core-darwin-arm64/package.json'),
          };
        case 'x64':
          return {
            binary: require('@snowflake/sdk-core-darwin-x64'),
            packageJson: require('@snowflake/sdk-core-darwin-x64/package.json'),
          };
      }
      break;
    case 'linux': {
      const isMusl = getLibcDetails().family === 'musl';
      switch (arch) {
        case 'arm64':
          return isMusl
            ? {
                binary: require('@snowflake/sdk-core-linux-arm64-musl'),
                packageJson: require('@snowflake/sdk-core-linux-arm64-musl/package.json'),
              }
            : {
                binary: require('@snowflake/sdk-core-linux-arm64-gnu'),
                packageJson: require('@snowflake/sdk-core-linux-arm64-gnu/package.json'),
              };
        case 'x64':
          return isMusl
            ? {
                binary: require('@snowflake/sdk-core-linux-x64-musl'),
                packageJson: require('@snowflake/sdk-core-linux-x64-musl/package.json'),
              }
            : {
                binary: require('@snowflake/sdk-core-linux-x64-gnu'),
                packageJson: require('@snowflake/sdk-core-linux-x64-gnu/package.json'),
              };
      }
      break;
    }
    case 'win32':
      switch (arch) {
        case 'arm64':
          return {
            binary: require('@snowflake/sdk-core-win32-arm64-msvc'),
            packageJson: require('@snowflake/sdk-core-win32-arm64-msvc/package.json'),
          };
        case 'x64':
          return {
            binary: require('@snowflake/sdk-core-win32-x64-msvc'),
            packageJson: require('@snowflake/sdk-core-win32-x64-msvc/package.json'),
          };
        case 'ia32':
          return {
            binary: require('@snowflake/sdk-core-win32-ia32-msvc'),
            packageJson: require('@snowflake/sdk-core-win32-ia32-msvc/package.json'),
          };
      }
      break;
  }

  throw new Error(`Unsupported platform for @snowflake/sdk-core: ${platform}-${arch}.`);
}

const { binary: core, packageJson: corePackageJson } = getCore();
const { version: sdkVersion } = require('../../package.json') as PackageJson;

// An npm override, for example one that installs the FIPS build, can pin the
// native library to a different version than snowflake-sdk.
// The API between the two packages can change in any version.
if (corePackageJson.version !== sdkVersion) {
  throw new Error(
    `snowflake-sdk ${sdkVersion} needs ${corePackageJson.name} of the same version, but ${corePackageJson.version} is installed.`,
  );
}

if (getFips() === 1 && !core.getFipsStatus().isFips) {
  // TODO(SNOW-4646740): Add a Snowflake documentation how to use FIPS NodeJS driver and link it in error message.
  throw new Error(
    'Node.js runs in FIPS mode, but the Snowflake native library is not a FIPS build.',
  );
}

// TODO(SNOW-4710803):
// Refactor this:
// * core should be named bridge to not be confused with the sf_core
// * reexports add extra complexity, just export single default from this file
//   * have classes (like core.Connection) to be both class and a type (if possible)

// Users get this from the package exactly as is, under the same name.
// A change to it in the native core changes the public API of the package.
// Public types are not listed here. The file that exports a type to users
// imports it with `import type` from `binary-types.generated.js`.
export const getFipsStatus = core.getFipsStatus;

// Everything below is only for use inside the driver.
// Names must start with `Core` or `core`, so they are not confused with public names.
export const CoreConnection = core.Connection;
export const CoreRowStream = core.RowStream;
export const CoreStatement = core.Statement;
export const coreInitBridge = core.initBridge;
export const CoreColumn = core.Column;
export const coreFormatSnowflakeDate = core.formatSnowflakeDate;
export const CoreQueryBindingFormat = core.QueryBindingFormat;
export const coreSetCustomCredentialManager = core.setCustomCredentialManager;
export const coreLogEvent = core.logEvent;
export const coreSetLogLevel = core.setLogLevel;
export const coreNormalizeConnectionOptionKey = core.normalizeConnectionOptionKey;

export type CoreConnectionInstance = InstanceType<typeof CoreConnection>;
export type CoreRowStreamInstance = InstanceType<typeof CoreRowStream>;
export type CoreStatementInstance = InstanceType<typeof CoreStatement>;
export type CoreColumnInstance = InstanceType<typeof CoreColumn>;
export type CoreQueryBindings = CoreBinary.QueryBindings;
export type CoreConnectionTokenInfo = CoreBinary.ConnectionTokenInfo;
export type CoreWrapperIdentity = CoreBinary.WrapperIdentity;
export type CoreLogEvent = CoreBinary.LogEvent;
