import { XMLParser, XMLValidator } from 'fast-xml-parser';
import type { ConfigureOptions, LogLevel } from './public-types/index.js';
import { coreSetCustomCredentialManager } from './core/index.js';
import { invalidParameterError } from './error.js';
import { defaultLogger } from './logging/default-logger.js';
import { LOG_LEVEL_TO_CORE_VALUE } from './logging/log-level.js';
import { logger, logRouter } from './logging/logger.js';

const LOGGING_OPTIONS: (keyof ConfigureOptions)[] = [
  'logLevel',
  'logFilePath',
  'additionalLogToConsole',
  'customLogger',
];

type ResolvedConfig = Required<
  Omit<ConfigureOptions, 'customCredentialManager' | 'crlCacheDir' | 'customLogger'>
> &
  Pick<ConfigureOptions, 'crlCacheDir' | 'customLogger'>;

const buildDefaults = (): ResolvedConfig => ({
  logLevel: 'INFO',
  logFilePath: 'snowflake.log',
  additionalLogToConsole: true,
  customLogger: undefined,
  jsonColumnVariantParser: (rawColumnValue: string) => JSON.parse(rawColumnValue),
  xmlColumnVariantParser: (rawColumnValue: string) => {
    const validateResult = XMLValidator.validate(rawColumnValue);
    if (validateResult === true) {
      return new XMLParser(GlobalConfig.xmlParserConfig).parse(rawColumnValue);
    } else {
      throw new Error(validateResult.err.msg);
    }
  },
  xmlParserConfig: {},
  useEnvProxy: true,
  crlDownloadTimeout: 10000,
  crlDownloadMaxSize: 20 * 1024 * 1024,
  crlCacheValidityTime: 86400000,
  crlCacheDir: process.env.SNOWFLAKE_CRL_ON_DISK_CACHE_DIR,
});

export const GlobalConfig: ResolvedConfig = {
  ...buildDefaults(),
};

/**
 * Sets driver-wide options. A call changes only the options it sets. Options from
 * earlier calls stay.
 *
 * We recommend calling it once, before any connection is created. Some options apply
 * only to connections created after the call.
 */
export function updateGlobalConfig({ customCredentialManager, ...options }: ConfigureOptions) {
  if (customCredentialManager != null) {
    coreSetCustomCredentialManager(customCredentialManager);
  }
  const logLevel = parseLogLevel(options.logLevel);
  Object.assign(GlobalConfig, options, logLevel && { logLevel });

  if (LOGGING_OPTIONS.some((key) => key in options)) {
    applyLoggingOptions();
  }
}

// Backward compatibility with the 3.x driver, which accepted
// lowercase log levels even though TypeScript requires uppercase.
function parseLogLevel(value?: string): LogLevel | undefined {
  if (value === undefined) {
    return undefined;
  }
  const level = value.toUpperCase();
  if (!(level in LOG_LEVEL_TO_CORE_VALUE)) {
    throw invalidParameterError(`Invalid logLevel: ${value}`);
  }
  return level as LogLevel;
}

function applyLoggingOptions() {
  logRouter.syncLevel();
  if (!GlobalConfig.customLogger && GlobalConfig.logLevel !== 'OFF') {
    defaultLogger.openFile();
  }
  logger.info(
    'Configuring logger with level: %s, filePath: %s, additionalLogToConsole: %s, customLogger: %s',
    GlobalConfig.logLevel,
    GlobalConfig.logFilePath,
    GlobalConfig.additionalLogToConsole,
    GlobalConfig.customLogger !== undefined,
  );
}

export const resetGlobalConfig = () => {
  Object.assign(GlobalConfig, buildDefaults());
  coreSetCustomCredentialManager(null);
  defaultLogger.close();
  logRouter.syncLevel();
};
