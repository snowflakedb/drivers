from io import StringIO
from textwrap import dedent

import pytest

from snowflake.connector._internal.text_utils import SQLDelimiter, split_statements


@pytest.mark.parametrize(
    ("sql", "expected"),
    [
        (
            "CREATE PROCEDURE p() RETURNS INT LANGUAGE SQL AS BEGIN RETURN 1; END; SELECT 2;",
            [
                ("CREATE PROCEDURE p() RETURNS INT LANGUAGE SQL AS BEGIN RETURN 1; END;", False),
                ("SELECT 2;", False),
            ],
        ),
        (
            "BEGIN RETURN 1; END; SELECT 2;",
            [("BEGIN RETURN 1; END;", False), ("SELECT 2;", False)],
        ),
    ],
    ids=["stored_procedure", "anonymous_block"],
)
def test_scripting_blocks_are_single_statements(sql, expected):
    assert list(split_statements(StringIO(sql))) == expected


@pytest.mark.parametrize("comment_prefix", ["--", "//"])
@pytest.mark.parametrize("remove_comments", [True, False])
def test_split_with_comment(comment_prefix, remove_comments):
    query = dedent(
        f"""
        use database test_db;
        use schema public;
        select
        c1,
        c2, {comment_prefix} issue's here?
        c3
        from test;
        select current_timestamp() as ts;
        """
    )

    statements = list(split_statements(StringIO(query), remove_comments=remove_comments))

    expected_comment = "" if remove_comments else f"{comment_prefix} issue's here?"
    assert statements == [
        ("use database test_db;", False),
        ("use schema public;", False),
        (f"select\nc1,\nc2, {expected_comment}\nc3\nfrom test;", False),
        ("select current_timestamp() as ts;", False),
    ]


def test_put_and_custom_delimiter():
    assert list(split_statements(StringIO("PUT file://a @stage;"))) == [("PUT file://a @stage;", True)]
    statements = list(split_statements(StringIO("select 1 GO\nselect 2 GO"), delimiter=SQLDelimiter("GO")))
    assert statements == [("select 1 ;", False), ("select 2 ;", False)]


def test_delimiter_is_fixed_for_the_whole_stream():
    # Mutating the delimiter object mid-iteration has no effect; the delimiter
    # is captured once when split_statements() is called.
    delimiter = SQLDelimiter()
    out = []
    for stmt in split_statements(
        StringIO("select 1;\nselect 2 GO\nselect 3 GO\n"),
        delimiter=delimiter,
    ):
        out.append(stmt)
        delimiter.sql_delimiter = "GO"
    assert out == [("select 1;", False), ("select 2 GO\nselect 3 GO", False)]


def test_empty_delimiter():
    with pytest.raises(ValueError, match="SQL delimiter must not be empty"):
        list(split_statements(StringIO("select 1;"), delimiter=SQLDelimiter("")))
