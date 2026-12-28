import { describe, it, beforeAll, beforeEach, afterAll, expect } from 'vitest';
import type { Connection, RowStatement, SnowflakeError } from '../types/sdk-types.js';
import { createLiveConnection } from './utils/fixtures.js';
import {
  baseConnectionOptions,
  cancelStatementAsync,
  createTestConnection,
  destroyConnectionAsync,
  executeAsync,
  isRunningNewDriverWithBD,
} from './utils/index.js';
import { proxyAllTo, WiremockServer } from './utils/wiremock/index.js';

describe('Multi Statement', () => {
  let connection: Connection;

  beforeAll(async () => {
    connection = createTestConnection();
    await connection.connectAsync();
    await executeAsync(connection, 'alter session set MULTI_STATEMENT_COUNT=0');
  });

  afterAll(async () => {
    await destroyConnectionAsync(connection);
  });

  it('should execute a parameterised multi-statement query and stream every sub-result', async () => {
    let cellCount = 0;
    await new Promise<void>((resolve, reject) => {
      connection.execute({
        sqlText: 'select ?; select ?,3; select ?,5,6',
        binds: [1, 2, 4],
        streamResult: true,
        complete: (err, stmt) => {
          if (err) return reject(err);
          // With streamResult: true, the old driver calls complete first with the
          // outer multi-statement wrapper (no NextResult or rows), then with each
          // child statement.
          if (!('NextResult' in stmt)) return;
          stmt
            .streamRows()
            .on('error', reject)
            .on('data', (row: Record<string, unknown>) => {
              cellCount += Object.values(row).length;
            })
            .on('end', () => {
              if ('hasNext' in stmt && stmt.hasNext()) {
                stmt.NextResult();
              } else {
                resolve();
              }
            });
        },
      });
    });
    expect(cellCount).toBe(6);
  });

  it('should pass the rows of every sub-result to complete when streamResult is not set', async () => {
    const rowsPerResult: unknown[] = [];
    await new Promise<void>((resolve, reject) => {
      connection.execute({
        sqlText: 'select 1 as a; select 2 as b, 3 as c',
        complete: (err, stmt, rows) => {
          if (err) return reject(err);
          rowsPerResult.push(rows);
          if ('hasNext' in stmt && stmt.hasNext()) {
            stmt.NextResult();
          } else {
            resolve();
          }
        },
      });
    });
    expect(rowsPerResult).toEqual([[{ A: 1 }], [{ B: 2, C: 3 }]]);
  });

  it('should expose multi-statement navigation on RowStatement', async () => {
    const { statement } = await executeAsync(connection, 'select 1');

    if (isRunningNewDriverWithBD('BD#50')) {
      expect('hasNext' in statement).toBe(true);
      expect('NextResult' in statement).toBe(true);
      if ('hasNext' in statement && 'NextResult' in statement) {
        expect(statement.hasNext()).toBe(false);
        const sqlText = statement.getSqlText();
        const queryId = statement.getQueryId();
        statement.NextResult();
        expect(statement.hasNext()).toBe(false);
        expect(statement.getSqlText()).toBe(sqlText);
        expect(statement.getQueryId()).toBe(queryId);
      }
    } else {
      expect('hasNext' in statement).toBe(false);
      expect('NextResult' in statement).toBe(false);
    }
  });

  it('should expose the per-statement SQL text while iterating with NextResult', async () => {
    const sqlText = 'select 1; select 2,3; select 4,5,6';
    const expectedSqlTexts = sqlText.split(';');

    const seenSqlTexts: string[] = [];
    await new Promise<void>((resolve, reject) => {
      connection.execute({
        sqlText,
        complete: (err, stmt) => {
          if (err) return reject(err);
          seenSqlTexts.push(stmt.getSqlText()!);
          if ('hasNext' in stmt && stmt.hasNext()) {
            stmt.NextResult();
          } else {
            resolve();
          }
        },
      });
    });

    expect(seenSqlTexts).toEqual(expectedSqlTexts);
  });
});

async function executeMultiStatementAsync(
  connection: Connection,
  sqlText: string,
  streamResult?: boolean,
): Promise<{ statement: RowStatement; nextResultAsync: () => Promise<RowStatement> }> {
  let settleNextResult:
    | ((error: SnowflakeError | undefined, statement: RowStatement) => void)
    | undefined;
  const statement = await new Promise<RowStatement & { NextResult(): void }>((resolve, reject) => {
    connection.execute({
      sqlText,
      streamResult,
      complete: (error, completedStatement) => {
        if (settleNextResult) {
          const settle = settleNextResult;
          settleNextResult = undefined;
          settle(error, completedStatement);
        } else if (error) {
          reject(error);
        } else if ('NextResult' in completedStatement) {
          // With streamResult: true, the old driver calls complete first with the
          // outer multi-statement wrapper (no NextResult or rows), then with the
          // first child statement.
          resolve(completedStatement);
        }
      },
    });
  });
  const nextResultAsync = () =>
    new Promise<RowStatement>((resolve, reject) => {
      settleNextResult = (error, nextStatement) => (error ? reject(error) : resolve(nextStatement));
      statement.NextResult();
    });
  return { statement, nextResultAsync };
}

describe('NextResult with Wiremock', () => {
  const RESULT_PATH = '/queries/[^/]+/result';
  const RESULT_DELAY_MS = 3_000;
  const liveUrl = `https://${baseConnectionOptions.host}`;
  let wiremock: WiremockServer;
  let connection: Connection;

  beforeAll(async () => {
    wiremock = await WiremockServer.spawn();
    await wiremock.stub(proxyAllTo(liveUrl));
    connection = await createLiveConnection(wiremock.connectionOptions, false);
    await executeAsync(connection, 'alter session set MULTI_STATEMENT_COUNT=0');
  });

  beforeEach(async () => {
    await wiremock.reset();
    await wiremock.stub(proxyAllTo(liveUrl));
  });

  afterAll(async () => {
    if (connection) {
      await destroyConnectionAsync(connection);
    }
    await wiremock?.destroy();
  });

  async function startDelayedNextResult(
    nextResultAsync: () => Promise<RowStatement>,
  ): Promise<{ advanced: Promise<RowStatement> }> {
    const fetchesBefore = (await wiremock.findRequests(RESULT_PATH)).length;
    await wiremock.stub({
      priority: 1,
      request: { method: 'GET', urlPathPattern: RESULT_PATH },
      response: { proxyBaseUrl: liveUrl, fixedDelayMilliseconds: RESULT_DELAY_MS },
    });
    const advanced = nextResultAsync();
    await expect
      .poll(async () => (await wiremock.findRequests(RESULT_PATH)).length, {
        interval: 50,
        timeout: RESULT_DELAY_MS / 2,
      })
      .toBeGreaterThan(fetchesBefore);
    return { advanced };
  }

  function getResultProperties(statement: RowStatement) {
    return {
      columnNames: statement.getColumns()!.map((column) => column.getName()),
      columnA: statement.getColumn('A')?.getName(),
      numRows: statement.getNumRows(),
      numUpdatedRows: statement.getNumUpdatedRows(),
      sessionState: statement.getSessionState(),
      sqlText: statement.getSqlText(),
      queryId: statement.getQueryId(),
      hasNext: 'hasNext' in statement && statement.hasNext(),
    };
  }

  async function getStreamedRows(statement: RowStatement): Promise<Record<string, unknown>[]> {
    const rows: Record<string, unknown>[] = [];
    for await (const row of statement.streamRows()) {
      rows.push(row as Record<string, unknown>);
    }
    return rows;
  }

  it('should return the previous result properties without waiting while the next result is fetched', async () => {
    const { statement, nextResultAsync } = await executeMultiStatementAsync(
      connection,
      'select 1 as A; select 2 as B union all select 3',
    );
    const before = getResultProperties(statement);
    const { advanced } = await startDelayedNextResult(nextResultAsync);

    const started = performance.now();
    const during = getResultProperties(statement);
    const elapsedMs = performance.now() - started;
    const after = getResultProperties(await advanced);

    expect(elapsedMs).toBeLessThan(RESULT_DELAY_MS / 2);
    expect(before).toMatchObject({
      columnNames: ['A'],
      columnA: 'A',
      numRows: 1,
      sqlText: 'select 1 as A',
      hasNext: true,
    });
    expect(after).toMatchObject({
      columnNames: ['B'],
      columnA: undefined,
      numRows: 2,
      sqlText: ' select 2 as B union all select 3',
      hasNext: false,
    });
    expect(after.queryId).not.toBe(before.queryId);
    expect(during).toEqual({
      ...before,
      sqlText: after.sqlText,
      queryId: after.queryId,
      hasNext: false,
    });
  });

  it('should stream the previous result rows without waiting while the next result is fetched', async () => {
    const { statement, nextResultAsync } = await executeMultiStatementAsync(
      connection,
      'select 1 as A; select 2 as B',
      true,
    );
    const { advanced } = await startDelayedNextResult(nextResultAsync);

    const started = performance.now();
    const rows = await getStreamedRows(statement);
    const elapsedMs = performance.now() - started;

    expect(elapsedMs).toBeLessThan(RESULT_DELAY_MS / 2);
    expect(rows).toEqual([{ A: 1 }]);
    expect(await getStreamedRows(await advanced)).toEqual([{ B: 2 }]);
  });

  it('should cancel the next statement without waiting while its result is fetched', async () => {
    const { statement, nextResultAsync } = await executeMultiStatementAsync(
      connection,
      'select 1; select 2',
    );
    const firstQueryId = statement.getQueryId()!;
    const { advanced } = await startDelayedNextResult(nextResultAsync);

    if (isRunningNewDriverWithBD('BD#116')) {
      const started = performance.now();
      await cancelStatementAsync(statement);
      const elapsedMs = performance.now() - started;

      expect(elapsedMs).toBeLessThan(RESULT_DELAY_MS / 2);
      const secondQueryId = (await advanced).getQueryId()!;
      expect(secondQueryId).not.toBe(firstQueryId);
      await expect
        .poll(async () =>
          (await wiremock.findRequests('/queries/.*abort-request.*')).map((request) => request.url),
        )
        .toEqual([expect.stringContaining(`/queries/${secondQueryId}/abort-request`)]);
    } else {
      await expect(cancelStatementAsync(statement)).rejects.toMatchObject({
        name: 'OperationFailedError',
        code: '000605',
        sqlState: '01000',
      } satisfies Partial<SnowflakeError>);
      await advanced;
    }
  });
});
