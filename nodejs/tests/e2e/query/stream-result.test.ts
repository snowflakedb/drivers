import { describe, expect, it } from 'vitest';
import type { Connection, FetchResultOptions, RowStatement } from '../../types/sdk-types.js';
import { createLiveConnection } from '../utils/fixtures.js';
import {
  executeAsync,
  fetchResultAsync,
  getResultFromQueryIdForTest,
  getResultsFromQueryIdAsync,
  isRunningNewDriverWithBD,
} from '../utils/index.js';

const SQL = 'SELECT seq4() AS ID FROM table(generator(rowCount => 3)) ORDER BY ID';
const EXPECTED_ROWS = [{ ID: 0 }, { ID: 1 }, { ID: 2 }];

async function expectStreamRowsRejected(statement: RowStatement): Promise<void> {
  if (isRunningNewDriverWithBD('BD#199')) {
    expect(() => statement.streamRows()).toThrow(
      expect.objectContaining({
        name: 'ClientError',
        code: undefined,
        message:
          'streamRows() requires streamResult: true when a complete callback is passed. Without it, the rows are passed to the complete callback.',
      }),
    );
  } else {
    expect(await statement.streamRows().toArray()).toEqual(EXPECTED_ROWS);
  }
}

describe('streamResult', () => {
  describe('execute', () => {
    it.each<{
      connection: boolean | undefined;
      statement: boolean | undefined;
      rowsFrom: 'complete' | 'streamRows';
    }>([
      { connection: undefined, statement: undefined, rowsFrom: 'complete' },
      { connection: undefined, statement: false, rowsFrom: 'complete' },
      { connection: undefined, statement: true, rowsFrom: 'streamRows' },
      { connection: false, statement: undefined, rowsFrom: 'complete' },
      { connection: false, statement: false, rowsFrom: 'complete' },
      { connection: false, statement: true, rowsFrom: 'streamRows' },
      { connection: true, statement: undefined, rowsFrom: 'streamRows' },
      { connection: true, statement: false, rowsFrom: 'complete' },
      { connection: true, statement: true, rowsFrom: 'streamRows' },
    ])(
      'should return rows from $rowsFrom when connection streamResult is $connection and statement streamResult is $statement',
      async ({
        connection: connectionStreamResult,
        statement: statementStreamResult,
        rowsFrom,
      }) => {
        const connection = await createLiveConnection({ streamResult: connectionStreamResult });
        const { statement, rows } = await executeAsync(connection, SQL, {
          streamResult: statementStreamResult,
        });

        if (rowsFrom === 'streamRows') {
          expect(rows).toBeUndefined();
          expect(await statement.streamRows().toArray()).toEqual(EXPECTED_ROWS);
        } else {
          expect(rows).toEqual(EXPECTED_ROWS);
          await expectStreamRowsRejected(statement);
        }
      },
    );

    // These tests rely on row count and payload size to trigger multi-chunk responses and do not
    // verify that the server actually returned more than one chunk.
    it('should allow calling streamRows multiple times sequentially across multiple chunks', async () => {
      const connection = await createLiveConnection({ streamResult: true });
      const { statement } = await executeAsync(
        connection,
        "SELECT seq4() AS ID, repeat('a', 100) AS PAYLOAD FROM table(generator(rowCount => 10000)) ORDER BY ID",
      );

      const first = (await statement.streamRows().toArray()) as Array<{
        ID: number;
        PAYLOAD: string;
      }>;
      const second = (await statement.streamRows().toArray()) as Array<{
        ID: number;
        PAYLOAD: string;
      }>;

      expect(first).toHaveLength(10000);
      expect(first[0]!.ID).toBe(0);
      expect(first[9999]!.ID).toBe(9999);
      expect(second).toEqual(first);
    });

    it('should allow calling streamRows multiple times concurrently across multiple chunks', async () => {
      const connection = await createLiveConnection({ streamResult: true });
      const { statement } = await executeAsync(
        connection,
        "SELECT seq4() AS ID, repeat('a', 100) AS PAYLOAD FROM table(generator(rowCount => 10000)) ORDER BY ID",
      );

      const [first, second, third] = (await Promise.all([
        statement.streamRows().toArray(),
        statement.streamRows().toArray(),
        statement.streamRows().toArray(),
      ])) as Array<Array<{ ID: number; PAYLOAD: string }>>;

      expect(first).toHaveLength(10000);
      expect(first[0]!.ID).toBe(0);
      expect(first[9999]!.ID).toBe(9999);
      expect(second).toEqual(first);
      expect(third).toEqual(first);
    });

    it('should allow calling streamRows again after destroying an earlier stream', async () => {
      const connection = await createLiveConnection({ streamResult: true });
      const { statement } = await executeAsync(connection, SQL);

      const first = statement.streamRows();
      const firstRows: unknown[] = [];
      for await (const row of first) {
        firstRows.push(row);
        first.destroy();
        break;
      }
      expect(firstRows).toEqual([EXPECTED_ROWS[0]]);

      expect(await statement.streamRows().toArray()).toEqual(EXPECTED_ROWS);
    });

    it('should apply stream-level fetchAsString independently per streamRows call', async () => {
      const connection = await createLiveConnection({ streamResult: true });
      const { statement } = await executeAsync(connection, SQL);

      const [asNumbers, asStrings] = await Promise.all([
        statement.streamRows().toArray(),
        statement.streamRows({ fetchAsString: ['Number'] }).toArray(),
      ]);

      expect(asNumbers).toEqual(EXPECTED_ROWS);
      expect(asStrings).toEqual([{ ID: '0' }, { ID: '1' }, { ID: '2' }]);
    });

    it('should stream rows without streamResult when no complete callback is passed', async () => {
      const connection = await createLiveConnection();
      const statement = connection.execute({ sqlText: SQL });
      expect(await statement.streamRows().toArray()).toEqual(EXPECTED_ROWS);
    });

    it('should emit the query error on the stream when no complete callback is passed', async () => {
      const connection = await createLiveConnection();
      const statement = connection.execute({
        sqlText: 'SELECT * FROM A_TABLE_THAT_DOES_NOT_EXIST',
      });
      await expect(statement.streamRows().toArray()).rejects.toMatchObject({
        name: 'OperationFailedError',
        code: '002003',
        sqlState: '42S02',
        message: expect.stringContaining("Object 'A_TABLE_THAT_DOES_NOT_EXIST' does not exist"),
      });
    });
  });

  describe.each<{
    method: string;
    fetch: (
      connection: Connection,
      options: FetchResultOptions,
    ) => Promise<{ statement: RowStatement; rows: Record<string, unknown>[] }>;
    fetchWithoutComplete: (
      connection: Connection,
      options: Omit<FetchResultOptions, 'complete'>,
    ) => RowStatement | Promise<RowStatement>;
  }>([
    {
      method: 'fetchResult',
      fetch: (connection, options) => fetchResultAsync(connection, options).completion,
      fetchWithoutComplete: (connection, options) => connection.fetchResult(options),
    },
    {
      method: 'getResultsFromQueryId',
      fetch: (connection, options) => getResultsFromQueryIdAsync(connection, options),
      fetchWithoutComplete: (connection, options) =>
        getResultFromQueryIdForTest(connection, options),
    },
  ])('$method', ({ fetch, fetchWithoutComplete }) => {
    async function runQuery(connection: Connection): Promise<string> {
      const { statement } = await executeAsync(connection, SQL);
      return statement.getQueryId()!;
    }

    it('should leave rows for streamRows when the connection sets streamResult', async () => {
      const connection = await createLiveConnection({ streamResult: true });
      const queryId = await runQuery(connection);
      const { statement, rows } = await fetch(connection, { queryId });
      expect(rows).toBeUndefined();
      expect(await statement.streamRows().toArray()).toEqual(EXPECTED_ROWS);
    });

    it('should let its own streamResult override the connection streamResult', async () => {
      const connection = await createLiveConnection({ streamResult: true });
      const queryId = await runQuery(connection);
      const { statement, rows } = await fetch(connection, { queryId, streamResult: false });
      expect(rows).toEqual(EXPECTED_ROWS);
      await expectStreamRowsRejected(statement);
    });

    it('should reject streamRows when a complete callback is passed and streamResult is not set', async () => {
      const connection = await createLiveConnection();
      const queryId = await runQuery(connection);
      const { statement, rows } = await fetch(connection, { queryId });
      expect(rows).toEqual(EXPECTED_ROWS);
      await expectStreamRowsRejected(statement);
    });

    it('should stream rows without streamResult when no complete callback is passed', async () => {
      const connection = await createLiveConnection();
      const queryId = await runQuery(connection);
      const statement = await fetchWithoutComplete(connection, { queryId });
      expect(await statement.streamRows().toArray()).toEqual(EXPECTED_ROWS);
    });
  });
});
