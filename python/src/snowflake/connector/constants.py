"""Constants module for snowflake-connector-python."""

from enum import Enum, unique

from ._internal.authenticator_type import AuthenticatorType  # noqa: F401 - backward compatibility re-exports
from .config_manager import CONFIG_FILE, CONNECTIONS_FILE  # noqa: F401 - backward compatibility re-exports


@unique
class QueryStatus(Enum):
    RUNNING = 0
    ABORTING = 1
    SUCCESS = 2
    FAILED_WITH_ERROR = 3
    ABORTED = 4
    QUEUED = 5
    FAILED_WITH_INCIDENT = 6
    DISCONNECTED = 7
    RESUMING_WAREHOUSE = 8
    QUEUED_REPARING_WAREHOUSE = 9  # intentional typo, matches server-side QueryDTO.java
    RESTARTED = 10
    BLOCKED = 11
    NO_DATA = 12


# backward compatibility constant
UTF8 = "utf-8"

# Partner programs set this so CLIENT_ENVIRONMENT.APPLICATION is populated
# without passing ``application=`` to connect(). Mirrors snowflake-connector-python.
ENV_VAR_PARTNER = "SF_PARTNER"


class StatementParameterName:
    """Known statement-level parameter names.

    These correspond to the statement-scoped entries in sf_core's
    ``param_registry``.  Pass them via the ``parameters`` dict when
    executing a statement.
    """

    MULTI_STATEMENT_COUNT = "MULTI_STATEMENT_COUNT"
    ASYNC_EXECUTION = "ASYNC_EXECUTION"
    SKIP_UPLOAD_ON_CONTENT_MATCH = "skip_upload_on_content_match"


class SessionParameterName:
    """Known Snowflake session parameter names referenced by the connector."""

    CLIENT_STAGE_ARRAY_BINDING_THRESHOLD = "CLIENT_STAGE_ARRAY_BINDING_THRESHOLD"
    CLIENT_TELEMETRY_ENABLED = "CLIENT_TELEMETRY_ENABLED"


# Type code constants for PEP 249 compliance
# These match the indices from snowflake-connector-python for compatibility
FIXED = 0
REAL = 1
TEXT = 2
DATE = 3
TIMESTAMP = 4
VARIANT = 5
TIMESTAMP_LTZ = 6
TIMESTAMP_TZ = 7
TIMESTAMP_NTZ = 8
OBJECT = 9
ARRAY = 10
BINARY = 11
TIME = 12
BOOLEAN = 13
GEOGRAPHY = 14
GEOMETRY = 15
VECTOR = 16
MAP = 17
FILE = 18
INTERVAL_YEAR_MONTH = 19
INTERVAL_DAY_TIME = 20
# snowflake-connector-python's FIELD_TYPES ends at INTERVAL_DAY_TIME; codes from here on are not defined there.
IPADDRESS = 21

# Mapping from Snowflake type name to type code
_SNOWFLAKE_TYPE_TO_CODE = {
    "FIXED": FIXED,
    "NUMBER": FIXED,
    "DECIMAL": FIXED,
    "NUMERIC": FIXED,
    "INT": FIXED,
    "INTEGER": FIXED,
    "BIGINT": FIXED,
    "SMALLINT": FIXED,
    "TINYINT": FIXED,
    "BYTEINT": FIXED,
    "DECFLOAT": FIXED,
    "REAL": REAL,
    "FLOAT": REAL,
    "FLOAT4": REAL,
    "FLOAT8": REAL,
    "DOUBLE": REAL,
    "DOUBLE PRECISION": REAL,
    "TEXT": TEXT,
    "VARCHAR": TEXT,
    "CHAR": TEXT,
    "CHARACTER": TEXT,
    "STRING": TEXT,
    "DATE": DATE,
    "DATETIME": TIMESTAMP,
    "TIMESTAMP": TIMESTAMP,
    "TIMESTAMP_LTZ": TIMESTAMP_LTZ,
    "TIMESTAMP_NTZ": TIMESTAMP_NTZ,
    "TIMESTAMP_TZ": TIMESTAMP_TZ,
    "TIME": TIME,
    "VARIANT": VARIANT,
    "OBJECT": OBJECT,
    "ARRAY": ARRAY,
    "BINARY": BINARY,
    "VARBINARY": BINARY,
    "BOOLEAN": BOOLEAN,
    "GEOGRAPHY": GEOGRAPHY,
    "GEOMETRY": GEOMETRY,
    "VECTOR": VECTOR,
    "MAP": MAP,
    "FILE": FILE,
    "INTERVAL_YEAR_MONTH": INTERVAL_YEAR_MONTH,
    "INTERVAL_DAY_TIME": INTERVAL_DAY_TIME,
    "IPADDRESS": IPADDRESS,
}

# Python type name to Snowflake type name mapping.
# Used by JsonBindingConverter to infer the Snowflake type from a Python value.
# Mirrors PYTHON_TO_SNOWFLAKE_TYPE from the reference connector's converter.py.
_PYTHON_TO_SNOWFLAKE_TYPE = {
    "int": "FIXED",
    "long": "FIXED",
    "float": "REAL",
    "str": "TEXT",
    "unicode": "TEXT",
    "bool": "BOOLEAN",
    "bytes": "BINARY",
    "bytearray": "BINARY",
    "datetime": "TIMESTAMP_NTZ",
    "date": "DATE",
    "time": "TIME",
    "decimal": "FIXED",
    "struct_time": "TIMESTAMP_NTZ",
    "timedelta": "TIME",
    "nonetype": "ANY",
}


def _get_type_code(snowflake_type: str) -> int:
    """
    Get the type code for a Snowflake type name.

    Args:
        snowflake_type: Snowflake type name (e.g., "FIXED", "TEXT", "TIMESTAMP_NTZ")

    Returns:
        int: Type code for PEP 249 compliance
    """
    # Normalize type name: uppercase and strip leading/trailing whitespace (preserve internal spaces)
    normalized_type = snowflake_type.upper().strip()
    return _SNOWFLAKE_TYPE_TO_CODE.get(normalized_type, TEXT)  # Default to TEXT if unknown


# Reverse mapping: type code → canonical Snowflake type name.
# Public lookups kept compatible with the old snowflake-connector-python driver (e.g. dbt-snowflake).
FIELD_ID_TO_NAME: dict[int, str] = {
    FIXED: "FIXED",
    REAL: "REAL",
    TEXT: "TEXT",
    DATE: "DATE",
    TIMESTAMP: "TIMESTAMP",
    VARIANT: "VARIANT",
    TIMESTAMP_LTZ: "TIMESTAMP_LTZ",
    TIMESTAMP_TZ: "TIMESTAMP_TZ",
    TIMESTAMP_NTZ: "TIMESTAMP_NTZ",
    OBJECT: "OBJECT",
    ARRAY: "ARRAY",
    BINARY: "BINARY",
    TIME: "TIME",
    BOOLEAN: "BOOLEAN",
    GEOGRAPHY: "GEOGRAPHY",
    GEOMETRY: "GEOMETRY",
    VECTOR: "VECTOR",
    MAP: "MAP",
    FILE: "FILE",
    INTERVAL_YEAR_MONTH: "INTERVAL_YEAR_MONTH",
    INTERVAL_DAY_TIME: "INTERVAL_DAY_TIME",
    IPADDRESS: "IPADDRESS",
}

FIELD_NAME_TO_ID: dict[str, int] = {name: code for code, name in FIELD_ID_TO_NAME.items()}
