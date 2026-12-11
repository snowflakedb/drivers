import { describe, expect, it } from 'vitest';
import type { Connection, FetchResultOptions, RowStatement } from '../../types/sdk-types.js';
import { createLiveConnection } from '../utils/fixtures.js';
import { executeAsync, fetchResultAsync, getResultsFromQueryIdAsync } from '../utils/index.js';

const SQL = 'SELECT seq4() AS ID FROM table(generator(rowCount => 3)) ORDER BY ID';
const EXPECTED_ROWS = [{ ID: 0 }, { ID: 1 }, { ID: 2 }];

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

    // TODO(SNOW-4368795): decide how to handle a case where user didn't set streamResult: true
    // and the result is already drained (see RowStatementImpl.streamRows).
    it('should allow calling streamRows after execute without streamResult', async () => {
      const connection = await createLiveConnection({ streamResult: false });
      const { statement, rows } = await executeAsync(connection, SQL);

      expect(rows).toEqual(EXPECTED_ROWS);
      expect(await statement.streamRows().toArray()).toEqual(EXPECTED_ROWS);
    });
  });

  describe.each<{
    method: string;
    fetch: (
      connection: Connection,
      options: FetchResultOptions,
    ) => Promise<{ statement: RowStatement; rows: Record<string, unknown>[] }>;
  }>([
    {
      method: 'fetchResult',
      fetch: (connection, options) => fetchResultAsync(connection, options).completion,
    },
    {
      method: 'getResultsFromQueryId',
      fetch: (connection, options) => getResultsFromQueryIdAsync(connection, options),
    },
  ])('$method', ({ fetch }) => {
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
      const { rows } = await fetch(connection, { queryId, streamResult: false });
      expect(rows).toEqual(EXPECTED_ROWS);
    });
  });
});
