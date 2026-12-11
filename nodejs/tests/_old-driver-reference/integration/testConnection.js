const snowflake = require('./../../lib/snowflake').default;
const assert = require('assert');
const connOption = require('./connectionOptions');
const testUtil = require('./testUtil');

describe('Connection test', function () {
  // since-snapshot: changed in 1d612199 (earlier version was migrated and removed from this folder)
  it('Wrong Username', function (done) {
    const connection = snowflake.createConnection(connOption.wrongUserName);
    connection.connect(function (err) {
      assert.ok(err, 'Username is an empty string');
      assert.match(err.message, /Incorrect username or password was specified/);
      done();
    });
  });

  // since-snapshot: changed in 1d612199 (earlier version was migrated and removed from this folder)
  it('Wrong Password', function (done) {
    const connection = snowflake.createConnection(connOption.wrongPwd);
    connection.connect(function (err) {
      assert.ok(err, 'Password is an empty string');
      assert.match(err.message, /Incorrect username or password was specified/);
      done();
    });
  });
});

describe('Connection test - connection pool', function () {
  this.timeout(30000);

  // since-snapshot: changed in 1d612199 (earlier version was migrated and removed from this folder)
  it('wrong password - use', async function () {
    const connectionPool = snowflake.createPool(connOption.wrongPwd, {
      max: 10,
      min: 1,
    });

    assert.equal(connectionPool.max, 10);
    assert.equal(connectionPool.min, 1);
    assert.equal(connectionPool.size, 1);

    try {
      // Use the connection pool, automatically creates a new connection
      await connectionPool.use(async (connection) => {
        testUtil.assertConnectionActive(connection);
        assert.equal(connectionPool.size, 1);
      });
    } catch (err) {
      assert.match(err.message, /Incorrect username or password was specified/);
    }
  });

  // since-snapshot: changed in 1d612199 (earlier version was migrated and removed from this folder)
  it('wrong password - acquire', async function () {
    const connectionPool = snowflake.createPool(connOption.wrongPwd, {
      max: 10,
      min: 1,
    });

    assert.equal(connectionPool.max, 10);
    assert.equal(connectionPool.min, 1);
    assert.equal(connectionPool.size, 1);

    try {
      await connectionPool.acquire();
    } catch (err) {
      assert.match(err.message, /Incorrect username or password was specified/);
    }
  });
});

// TODO: Parking heartbeat for now.
// When implementing in UD:
// - .heartbeat() + .heartbeatAsync() should be removed (not in public documentation).
describe('Connection Test - Heartbeat', () => {
  let connection;

  before(async () => {
    connection = snowflake.createConnection(connOption.valid);
    await testUtil.connectAsync(connection);
  });

  after(async () => {
    await testUtil.destroyConnectionAsync(connection);
  });

  it('call heartbeat url with default callback', () => {
    connection.heartbeat();
  });

  it('call heartbeat url with callback', (done) => {
    connection.heartbeat((err) => (err ? done(err) : done()));
  });

  it('call heartbeat url as promise', async () => {
    const rows = await connection.heartbeatAsync();
    assert.deepEqual(rows, [{ 1: 1 }]);
  });
});
