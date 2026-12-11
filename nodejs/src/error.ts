import type { SnowflakeError } from './public-types/index.js';
import { logger } from './logging/index.js';

interface ErrorReporter {
  sendErrorTelemetryEvent(exceptionType: string, errorSource: string): void;
}

export function tryWithErrorReporter<T>(
  reporter: ErrorReporter,
  errorSource: string,
  fn: () => T,
): T {
  try {
    return fn();
  } catch (err) {
    const exceptionType = err instanceof Error ? err.name : typeof err;
    try {
      reporter.sendErrorTelemetryEvent(exceptionType, errorSource);
    } catch (reportErr) {
      logger.debug(
        `Failed to send ${exceptionType} error telemetry: ${reportErr instanceof Error ? reportErr.name : typeof reportErr}`,
      );
    }
    throw err;
  }
}

export function invalidParameterError(message: string): SnowflakeError {
  return Object.assign(new Error(message) as SnowflakeError, {
    name: 'InvalidParameterError',
    // Every driver error has a `code` key, even when it has no code, as in 3.x.
    code: undefined,
  });
}
