// Old driver test file test/unit/url_util_test.js. Reduced to tests added or changed after snapshot 415160294a. Tests that existed at the snapshot and are unchanged were migrated/removed earlier and are intentionally not repeated here.
const URLUtil = require('./../../lib/url_util');
const assert = require('assert');

describe('URLUtil', function () {
  // since-snapshot: changed in 224f0faf (earlier version was removed from this folder, #1318)
  // was: 3 isValidURL assertions; now: also asserts 'https://my_account.snowflakecomputing.com' (underscore host) is valid
  it('Valid URL', function () {
    assert.ok(URLUtil.isValidURL('https://ssoTestURL.okta.com'));
    assert.ok(URLUtil.isValidURL('https://ssoTestURL.okta.com:8080'));
    assert.ok(URLUtil.isValidURL('https://ssoTestURL.okta.com/testpathvalue'));
    assert.ok(URLUtil.isValidURL('https://my_account.snowflakecomputing.com'));
  });
});
