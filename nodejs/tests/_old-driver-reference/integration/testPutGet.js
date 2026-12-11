// Old driver test file test/integration/testPutGet.js. Reduced to tests added or changed after snapshot 415160294a, except that the 'PUT GET test with different size' describe is complete (restored 2026-12-03). Tests that existed at the snapshot and are unchanged were migrated/removed earlier and are intentionally not repeated here.
const snowflake = require('./../../lib/snowflake').default;
const connOption = require('./connectionOptions');
const fs = require('fs');
const testUtil = require('./testUtil');
const os = require('os');
const path = require('path');
const assert = require('assert');
const { randomizeName } = require('./testUtil');

const DATABASE_NAME = connOption.valid.database;
const SCHEMA_NAME = connOption.valid.schema;

const UPLOADED = 'UPLOADED';
const DOWNLOADED = 'DOWNLOADED';

const COL1 = 'C1';
const COL2 = 'C2';
const COL3 = 'C3';

function getPlatformTmpPath(tmpPath) {
  let location = `file://${tmpPath}`;
  // Windows user contains a '~' in the path which causes an error
  if (process.platform === 'win32') {
    const fileName = path.basename(tmpPath);
    location = `file://${process.env.USERPROFILE}\\AppData\\Local\\Temp\\${fileName}`;
  }
  return location;
}

// since-snapshot: changed in 0b310dd2 (earlier version was migrated and removed from this folder)
describe('PUT GET test with different size', function () {
  let connection;
  const TEMP_TABLE_NAME = randomizeName('TEMP_TABLE');
  const stage = `@${DATABASE_NAME}.${SCHEMA_NAME}.%${TEMP_TABLE_NAME}`;
  const createTable = `create or replace table ${TEMP_TABLE_NAME} (${COL1} STRING, ${COL2} STRING, ${COL3} STRING)`;
  const removeFile = `REMOVE ${stage}`;
  const dropTable = `DROP TABLE IF EXISTS ${TEMP_TABLE_NAME}`;

  let zeroByteFile = null;
  let largeFile = null;
  let tmpDir = null;
  let zeroByteFilePath = '';
  let largeFilePath = '';
  let tmpdirPath = '';
  let getQuery = '';

  before(async () => {
    // Create a temp file without specified file extension
    zeroByteFile = testUtil.createTempFile(os.tmpdir(), testUtil.createRandomFileName());
    largeFile = testUtil.createTempFile(os.tmpdir(), testUtil.createRandomFileName());
    // Create a tmp folder for downloaded files
    tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'get'));
    // Create a file of 100 MB
    const fh = fs.openSync(largeFile, 'w');
    fs.writeSync(fh, 'ok', Math.max(0, 100 * 1024 * 1024 - 2));
    fs.closeSync(fh);

    zeroByteFilePath = getPlatformTmpPath(zeroByteFile);
    largeFilePath = getPlatformTmpPath(largeFile);
    tmpdirPath = getPlatformTmpPath(tmpDir);
    getQuery = `GET ${stage} ${tmpdirPath}`;

    connection = testUtil.createConnection();
    await testUtil.connectAsync(connection);
    await testUtil.executeCmdAsync(connection, createTable);
  });

  afterEach(async () => {
    await testUtil.executeCmdAsync(connection, removeFile);
  });

  after(async () => {
    testUtil.deleteFileSyncIgnoringErrors(zeroByteFile);
    testUtil.deleteFileSyncIgnoringErrors(largeFile);
    testUtil.deleteFolderSyncIgnoringErrors(tmpDir);
    await testUtil.executeCmdAsync(connection, dropTable);
    await testUtil.destroyConnectionAsync(connection);
  });

  // since-snapshot: changed in 0b310dd2 (callback style converted to async/await)
  it('zero byte file', async function () {
    await executePutWithFileSize(`PUT ${zeroByteFilePath} ${stage} AUTO_COMPRESS=FALSE`, 0);
    await executeGetWithFileSize(getQuery, 0);
  });

  [true, false].forEach(function (enableExperimentalMultipartUploads) {
    // since-snapshot: changed in 0b310dd2 (earlier version was migrated and removed from this folder)
    // was: 'large size file' (callback style, no flag); now: parameterized on snowflake.configure({ enableExperimentalMultipartUploads }), reset to false in finally
    it(`large size file (enableExperimentalMultipartUploads=${enableExperimentalMultipartUploads})`, async function () {
      snowflake.configure({ enableExperimentalMultipartUploads });
      try {
        await executePutWithFileSize(
          `PUT ${largeFilePath} ${stage} AUTO_COMPRESS=FALSE`,
          100 * 1024 * 1024,
        );
        await executeGetWithFileSize(getQuery, 100 * 1024 * 1024);
      } finally {
        // Always disable the experimental flag so it never leaks into other tests.
        snowflake.configure({ enableExperimentalMultipartUploads: false });
      }
    });
  });

  // since-snapshot: changed in 0b310dd2 (earlier version was migrated and removed from this folder)
  function executePutWithFileSize(putQuery, fileSize) {
    return new Promise(function (resolve, reject) {
      connection.execute({
        sqlText: putQuery,
        complete: function (err, stmt) {
          if (err) {
            reject(err);
          } else {
            const stream = stmt.streamRows();
            stream.on('error', function (err) {
              reject(err);
            });
            stream.on('data', function (row) {
              // Check the file is correctly uploaded
              assert.strictEqual(row['status'], UPLOADED);
              assert.strictEqual(row.targetSize, fileSize);
            });
            stream.on('end', function () {
              resolve();
            });
          }
        },
      });
    });
  }

  // since-snapshot: changed in 0b310dd2 (earlier version was migrated and removed from this folder)
  function executeGetWithFileSize(getQuery, fileSize) {
    return new Promise(function (resolve, reject) {
      connection.execute({
        sqlText: getQuery,
        complete: function (err, stmt) {
          if (err) {
            reject(err);
          } else {
            const stream = stmt.streamRows();
            stream.on('error', function (err) {
              reject(err);
            });
            stream.on('data', function (row) {
              assert.strictEqual(row['status'], DOWNLOADED);
              // Verify the size of the file
              const file = path.join(tmpDir, row.file);
              const size = fs.statSync(file).size;
              assert.strictEqual(size, fileSize);
            });
            stream.on('end', function () {
              resolve();
            });
          }
        },
      });
    });
  }
});

describe('PUT GET test with relative path and current working directory', function () {
  let connection;
  const TEMP_TABLE_NAME = randomizeName('TEMP_TABLE');
  const stage = `@${DATABASE_NAME}.${SCHEMA_NAME}.%${TEMP_TABLE_NAME}`;
  const createTable = `create or replace table ${TEMP_TABLE_NAME} (${COL1} STRING, ${COL2} STRING, ${COL3} STRING)`;
  const removeFile = `REMOVE ${stage}`;
  const dropTable = `DROP TABLE IF EXISTS ${TEMP_TABLE_NAME}`;

  let tmpFile = null;
  let tmpDir = null;
  let tmpFileDir = '';
  let relativeTmpFilePath = '';
  let getQuery = '';

  before(async () => {
    // Create a temp file without specified file extension
    tmpFile = testUtil.createTempFile(os.tmpdir(), testUtil.createRandomFileName());
    // Obtain the directory path for this tmp file, which will be passed as cwd to execute command
    tmpFileDir = path.dirname(tmpFile);
    // Create a tmp folder for downloaded files
    tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'get'));
    // Create a file of 10 B
    const fh = fs.openSync(tmpFile, 'w');
    fs.writeSync(fh, 'ok', Math.max(0, 10 * 1024 - 2));
    fs.closeSync(fh);

    // This is the relative path used in the PUT query
    relativeTmpFilePath = getRelativePlatformTmpFilePath(tmpFile);
    // Note that the GET query uses a relative path as well
    getQuery = `GET ${stage} file://.`;

    connection = testUtil.createConnection();
    await testUtil.connectAsync(connection);
    await testUtil.executeCmdAsync(connection, createTable);
  });

  afterEach(async () => {
    await testUtil.executeCmdAsync(connection, removeFile);
  });

  after(async () => {
    testUtil.deleteFileSyncIgnoringErrors(tmpFile);
    testUtil.deleteFolderSyncIgnoringErrors(tmpDir);
    await testUtil.executeCmdAsync(connection, dropTable);
    await testUtil.destroyConnectionAsync(connection);
  });

  it('uses the provided context for current working directory when SQL text uses relative path', function (done) {
    async.series(
      [
        function (callback) {
          executePutWithCwd(
            `PUT ${relativeTmpFilePath} ${stage} AUTO_COMPRESS=FALSE`,
            10 * 1024,
            callback,
          );
        },
        function (callback) {
          executeGetWithCwd(getQuery, 10 * 1024, callback);
        },
      ],
      done,
    );
  });

  function executePutWithCwd(putQuery, fileSize, callback) {
    connection.execute({
      cwd: tmpFileDir,
      sqlText: putQuery,
      complete: function (err, stmt) {
        if (err) {
          callback(err);
        } else {
          const stream = stmt.streamRows();
          stream.on('error', function (err) {
            callback(err);
          });
          stream.on('data', function (row) {
            // Check the file is correctly uploaded
            assert.strictEqual(row['status'], UPLOADED);
            assert.strictEqual(row.targetSize, fileSize);
          });
          stream.on('end', function () {
            callback();
          });
        }
      },
    });
  }

  function executeGetWithCwd(getQuery, fileSize, callback) {
    connection.execute({
      cwd: tmpDir,
      sqlText: getQuery,
      complete: function (err, stmt) {
        if (err) {
          callback(err);
        } else {
          const stream = stmt.streamRows();
          stream.on('error', function (err) {
            callback(err);
          });
          stream.on('data', function (row) {
            assert.strictEqual(row['status'], DOWNLOADED);
            // Verify the size of the file
            const file = path.join(tmpDir, row.file);
            const size = fs.statSync(file).size;
            assert.strictEqual(size, fileSize);
          });
          stream.on('end', function () {
            callback();
          });
        }
      },
    });
  }
});

describe('PUT GET test with error', function () {
  let connection;
  const TEMP_TABLE_NAME = randomizeName('TEMP_TABLE');
  const stage = `@${DATABASE_NAME}.${SCHEMA_NAME}.%${TEMP_TABLE_NAME}`;
  const stageNotExist = `@${DATABASE_NAME}.${SCHEMA_NAME}.%NONEXISTTABLE`;
  const createTable = `create or replace table ${TEMP_TABLE_NAME} (${COL1} STRING, ${COL2} STRING, ${COL3} STRING)`;
  const removeFile = `REMOVE ${stage}`;
  const dropTable = `DROP TABLE IF EXISTS ${TEMP_TABLE_NAME}`;

  let tmpFile = null;
  let tmpfilePath = null;

  before(async () => {
    // Create a temp file without specified file extension
    tmpFile = testUtil.createTempFile(os.tmpdir(), testUtil.createRandomFileName());
    tmpfilePath = getPlatformTmpPath(tmpFile);

    connection = testUtil.createConnection();
    await testUtil.connectAsync(connection);
    await testUtil.executeCmdAsync(connection, createTable);
  });

  after(async () => {
    testUtil.deleteFileSyncIgnoringErrors(tmpFile);

    await testUtil.executeCmdAsync(connection, removeFile);
    await testUtil.executeCmdAsync(connection, dropTable);
    await testUtil.destroyConnectionAsync(connection);
  });

  it('file not exist', function (done) {
    async.series(
      [
        function (callback) {
          verifyCompilationError(`PUT file_not_exist.txt ${stage}  OVERWRITE=true`, callback);
        },
      ],
      done,
    );
  });

  it('compresssed file not exist', function (done) {
    async.series(
      [
        function (callback) {
          verifyCompilationError(`PUT file_not_exist.gzip ${stage}  OVERWRITE=true`, callback);
        },
      ],
      done,
    );
  });

  it('stage not exist', function (done) {
    async.series(
      [
        function (callback) {
          verifyCompilationError(`PUT ${tmpfilePath} ${stageNotExist}`, callback);
        },
      ],
      done,
    );
  });

  function verifyCompilationError(putQuery, callback) {
    connection.execute({
      sqlText: putQuery,
      complete: function (err) {
        if (err) {
          assert.strictEqual(err.data.type, 'COMPILATION');
          callback();
        } else {
          assert.ok(err, 'there should be an error');
        }
      },
    });
  }
});
