import pytest

from snowflake.connector.errors import ProgrammingError

from ...compatibility import NEW_DRIVER_ONLY, OLD_DRIVER_ONLY
from ...conftest import run_against_sync_and_async


pytestmark = run_against_sync_and_async


class TestExecuteTimeout:
    def test_should_cancel_query_that_exceeds_execute_timeout(self, cursor):
        # Given Snowflake client is logged in
        # When Query "SELECT SYSTEM$WAIT(30)" is executed with timeout 2
        with pytest.raises(ProgrammingError) as excinfo:
            cursor.execute("SELECT SYSTEM$WAIT(30)", timeout=2)

        # Then the query is cancelled with SQLSTATE 57014
        assert excinfo.value.sqlstate == "57014"
        assert excinfo.value.sfqid
        if NEW_DRIVER_ONLY("BD#execute-timeout-server-side"):
            assert excinfo.value.errno == 630
            assert "Statement reached its statement or warehouse timeout of 2 second(s)" in excinfo.value.msg
        elif OLD_DRIVER_ONLY("BD#execute-timeout-server-side"):
            assert excinfo.value.errno == 604
            assert "SQL execution was cancelled by the client due to a timeout" in excinfo.value.msg

    def test_should_return_result_when_query_finishes_within_execute_timeout(self, cursor):
        # Given Snowflake client is logged in
        # When Query "SELECT 1" is executed with timeout 60
        cursor.execute("SELECT 1", timeout=60)

        # Then the result is returned
        assert cursor.fetchone() == (1,)

    def test_should_not_change_session_statement_timeout(self, cursor):
        # Given Snowflake client is logged in
        cursor.execute("SHOW PARAMETERS LIKE 'STATEMENT_TIMEOUT_IN_SECONDS' IN SESSION")
        session_timeout_before = cursor.fetchone()[1]

        # When Query "SELECT 1" is executed with timeout 2
        cursor.execute("SELECT 1", timeout=2)

        # Then the session STATEMENT_TIMEOUT_IN_SECONDS is unchanged
        cursor.execute("SHOW PARAMETERS LIKE 'STATEMENT_TIMEOUT_IN_SECONDS' IN SESSION")
        assert cursor.fetchone()[1] == session_timeout_before
