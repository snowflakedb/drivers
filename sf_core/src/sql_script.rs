//! Lexical splitter for a SQL script.
//!
//! Finds statement boundaries while tracking quotes, `$$` bodies, comments, and
//! Snowflake Scripting `BEGIN...END` blocks. It does not parse statement grammar.
//! Unterminated quotes, comments, or dollar quotes keep the remainder in one
//! statement; unclosed scripting blocks fall back to ordinary splitting.

use std::fmt;

/// How to split one script.
///
/// `delimiter` is fixed for the whole script. `remove_comments` drops comments
/// from [`StatementSpan::text`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitOptions {
    pub delimiter: String,
    pub remove_comments: bool,
}

impl Default for SplitOptions {
    fn default() -> Self {
        Self {
            delimiter: ";".to_owned(),
            remove_comments: false,
        }
    }
}

/// `Sql` is ordinary statement text. `Command` is a `!` line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementKind {
    Sql,
    Command,
}

/// One statement in a script.
///
/// `start` and `end` are Unicode scalar offsets into the original script, not
/// byte offsets. The range is the source extent before stripping. [`Self::text`]
/// rewrites the delimiter as `;`, applies comment removal, and strips
/// surrounding whitespace, so it is not always `script[start..end]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementSpan {
    pub start: usize,
    pub end: usize,
    pub kind: StatementKind,
    pub is_file_transfer: Option<bool>,
    pub text: String,
}

/// `SplitOptions::delimiter` was empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmptySqlDelimiter;

impl fmt::Display for EmptySqlDelimiter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SQL delimiter must not be empty")
    }
}

impl std::error::Error for EmptySqlDelimiter {}

/// Split `sql` into statement spans.
///
/// Unterminated quotes, comments, or dollar quotes retain the rest of the script.
/// Unclosed scripting blocks fall back to ordinary statement splitting.
pub fn split_sql_script(
    sql: &str,
    options: &SplitOptions,
) -> Result<Vec<StatementSpan>, EmptySqlDelimiter> {
    let lexer = run_lexer(sql, options, true)?;
    if lexer.has_unclosed_block() {
        let fallback_start = lexer.unclosed_start.unwrap_or(0);
        let split_at = lexer
            .out
            .partition_point(|span| span.start < fallback_start);
        let mut completed = lexer.out;
        completed.truncate(split_at);
        let byte_start = sql
            .char_indices()
            .nth(fallback_start)
            .map_or(sql.len(), |(byte_index, _)| byte_index);
        let mut fallback = run_lexer(&sql[byte_start..], options, false)?.out;
        for span in &mut fallback {
            span.start += fallback_start;
            span.end += fallback_start;
        }
        completed.extend(fallback);
        return Ok(completed);
    }
    Ok(lexer.out)
}

fn run_lexer(
    sql: &str,
    options: &SplitOptions,
    track_blocks: bool,
) -> Result<Lexer, EmptySqlDelimiter> {
    let mut lexer = Lexer::new(options, track_blocks)?;
    let mut byte_start = 0;
    let mut char_base = 0usize;
    for (i, c) in sql.char_indices() {
        if c == '\n' {
            let line = &sql[byte_start..=i];
            lexer.push_line(char_base, line);
            char_base += line.chars().count();
            byte_start = i + c.len_utf8();
        }
    }
    if byte_start < sql.len() {
        lexer.push_line(char_base, &sql[byte_start..]);
    }
    lexer.finish();
    Ok(lexer)
}

struct Delimiter {
    chars: Vec<char>,
    raw: String,
    bound_start: bool,
    bound_end: bool,
}

impl Delimiter {
    fn parse(raw: &str) -> Result<Self, EmptySqlDelimiter> {
        let chars: Vec<char> = raw.chars().collect();
        let (Some(&first), Some(&last)) = (chars.first(), chars.last()) else {
            return Err(EmptySqlDelimiter);
        };
        Ok(Self {
            bound_start: is_word_char(first),
            bound_end: is_word_char(last),
            chars,
            raw: raw.to_owned(),
        })
    }

    fn matches(&self, line: &[char], col: usize) -> bool {
        let n = self.chars.len();
        let Some(found) = line.get(col..col + n) else {
            return false;
        };
        if found != self.chars.as_slice() {
            return false;
        }
        if self.bound_start
            && col > 0
            && let Some(&prev) = line.get(col - 1)
            && (is_word_char(prev) || prev == '$')
            && !self.chars.iter().all(|&c| c == prev)
        {
            return false;
        }
        if self.bound_end
            && let Some(next) = line.get(col + n)
            && (is_word_char(*next) || *next == '$')
        {
            return false;
        }
        true
    }
}

struct Lexer {
    remove_comments: bool,
    track_blocks: bool,
    delimiter: Delimiter,
    in_quote: bool,
    quote_char: char,
    in_stage_reference: bool,
    in_comment: bool,
    in_dollar: bool,
    pieces: Vec<(String, bool)>,
    origin_start: Option<usize>,
    origin_end: usize,
    out: Vec<StatementSpan>,
    blocks: Vec<Block>,
    unclosed_start: Option<usize>,
    pending: PendingKeyword,
    definition_tracker: DefinitionTracker,
    last_token: String,
    in_declare: bool,
    parenthesis_depth: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Begin,
    DeclaredProcedure { restore_in_declare: bool },
    CaseExpression,
    CaseStatement,
}

/// One-token lookahead after a structural keyword.
///
/// `Begin`: saw `BEGIN`; waiting to see if the next token makes it a transaction
/// (`TRANSACTION`/`WORK`/`FROM`) or a named transaction (`NAME`) rather than a
/// scripting block.  `NamedTransaction`: saw `BEGIN NAME`; the next token being
/// `:=` means it is a variable assignment, not a transaction name.  `End`: saw
/// `END`; waiting for an optional compound suffix (`IF`, `FOR`, `CASE`, …).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingKeyword {
    None,
    Begin,
    NamedTransaction,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DefinitionState {
    None,
    PendingCreateObjectType,
    CreateProcedure,
    CreateTask,
    PendingAlterObjectType,
    AlterTask,
    AwaitingBodyBegin,
    DeclaredProcedure { restore_in_declare: bool },
    AwaitingDeclaredProcedureBegin { restore_in_declare: bool },
    DeclaredProcedureBodyDeclare { restore_in_declare: bool },
}

struct DefinitionTracker {
    state: DefinitionState,
}

impl DefinitionTracker {
    fn new() -> Self {
        Self {
            state: DefinitionState::None,
        }
    }

    fn reset(&mut self) {
        self.state = DefinitionState::None;
    }

    fn advance(
        &mut self,
        word: &str,
        last_token: &str,
        in_declare: bool,
        parenthesis_depth: usize,
    ) -> (bool, Option<bool>, bool) {
        let starts_statement = matches!(
            last_token,
            "" | ";" | "BEGIN" | "THEN" | "ELSE" | "DO" | "LOOP" | "REPEAT"
        );
        let mut begin_after_definition_as = false;
        let mut declared_procedure_begin = None;
        let mut declare_after_definition_as = false;
        self.state = match self.state {
            DefinitionState::None if starts_statement && word == "CREATE" => {
                DefinitionState::PendingCreateObjectType
            }
            DefinitionState::None if starts_statement && word == "ALTER" => {
                DefinitionState::PendingAlterObjectType
            }
            DefinitionState::None if in_declare && word == "PROCEDURE" => {
                DefinitionState::DeclaredProcedure {
                    restore_in_declare: in_declare,
                }
            }
            DefinitionState::PendingCreateObjectType => match word {
                "OR" | "ALTER" | "REPLACE" | "SECURE" | "TEMP" | "TEMPORARY" => {
                    DefinitionState::PendingCreateObjectType
                }
                "PROCEDURE" => DefinitionState::CreateProcedure,
                "TASK" => DefinitionState::CreateTask,
                _ => DefinitionState::None,
            },
            DefinitionState::CreateProcedure if word == "AS" && last_token == "EXECUTE" => {
                DefinitionState::CreateProcedure
            }
            DefinitionState::CreateProcedure if word == "AS" && parenthesis_depth > 0 => {
                DefinitionState::CreateProcedure
            }
            DefinitionState::CreateProcedure if word == "AS" => DefinitionState::AwaitingBodyBegin,
            DefinitionState::CreateTask if word == "AS" && parenthesis_depth > 0 => {
                DefinitionState::CreateTask
            }
            DefinitionState::CreateTask if word == "AS" => DefinitionState::AwaitingBodyBegin,
            DefinitionState::PendingAlterObjectType if word == "TASK" => DefinitionState::AlterTask,
            DefinitionState::AlterTask if word == "AS" && last_token == "MODIFY" => {
                DefinitionState::AwaitingBodyBegin
            }
            DefinitionState::DeclaredProcedure { restore_in_declare }
                if word == "AS" && parenthesis_depth > 0 =>
            {
                DefinitionState::DeclaredProcedure { restore_in_declare }
            }
            DefinitionState::DeclaredProcedure { restore_in_declare } if word == "AS" => {
                DefinitionState::AwaitingDeclaredProcedureBegin { restore_in_declare }
            }
            DefinitionState::AwaitingDeclaredProcedureBegin { restore_in_declare }
                if word == "DECLARE" =>
            {
                DefinitionState::DeclaredProcedureBodyDeclare { restore_in_declare }
            }
            DefinitionState::AwaitingDeclaredProcedureBegin { restore_in_declare } => {
                if word == "BEGIN" {
                    declared_procedure_begin = Some(restore_in_declare);
                }
                DefinitionState::None
            }
            DefinitionState::DeclaredProcedureBodyDeclare { restore_in_declare }
                if word == "BEGIN" && matches!(last_token, "DECLARE" | ";") =>
            {
                declared_procedure_begin = Some(restore_in_declare);
                DefinitionState::None
            }
            DefinitionState::DeclaredProcedureBodyDeclare { restore_in_declare } => {
                DefinitionState::DeclaredProcedureBodyDeclare { restore_in_declare }
            }
            DefinitionState::AwaitingBodyBegin => {
                begin_after_definition_as = word == "BEGIN";
                declare_after_definition_as = word == "DECLARE";
                DefinitionState::None
            }
            state => state,
        };
        (begin_after_definition_as, declared_procedure_begin, declare_after_definition_as)
    }
}

impl Lexer {
    fn new(options: &SplitOptions, track_blocks: bool) -> Result<Self, EmptySqlDelimiter> {
        Ok(Self {
            remove_comments: options.remove_comments,
            track_blocks,
            delimiter: Delimiter::parse(&options.delimiter)?,
            in_quote: false,
            quote_char: '\'',
            in_stage_reference: false,
            in_comment: false,
            in_dollar: false,
            pieces: Vec::new(),
            origin_start: None,
            origin_end: 0,
            out: Vec::new(),
            blocks: Vec::new(),
            unclosed_start: None,
            pending: PendingKeyword::None,
            definition_tracker: DefinitionTracker::new(),
            last_token: String::new(),
            in_declare: false,
            parenthesis_depth: 0,
        })
    }

    fn has_unclosed_block(&self) -> bool {
        self.in_declare
            || self
                .blocks
                .iter()
                .any(|block| matches!(block, Block::Begin | Block::DeclaredProcedure { .. }))
    }

    fn push_line(&mut self, line_base: usize, line: &str) {
        let chars: Vec<char> = line.chars().collect();
        let mut col = 0usize;
        let mut col0 = 0usize;
        loop {
            if col >= chars.len() {
                self.finish_line(line_base, &chars, col0, col.min(chars.len()));
                break;
            }
            if self.in_comment {
                self.advance_in_block_comment(line_base, &chars, &mut col, &mut col0);
                continue;
            }
            if self.in_dollar {
                self.advance_in_dollar_quote(line_base, &chars, &mut col, &mut col0);
                continue;
            }
            if self.in_quote {
                self.advance_in_quote(line_base, &chars, &mut col, &mut col0);
                continue;
            }
            if self.in_stage_reference {
                self.advance_in_stage_ref(&chars, &mut col);
                continue;
            }
            if chars[col] == '\'' || chars[col] == '"' {
                self.in_quote = true;
                self.quote_char = chars[col];
                col += 1;
                continue;
            }
            if chars[col] == ' ' || chars[col] == '\t' {
                self.push_source(line_base, &chars, col0, col + 1, true);
                col += 1;
                col0 = col;
                continue;
            }
            if is_inline_comment(&chars, col) && !window_has_scheme(&chars, col0, col) {
                self.push_source(line_base, &chars, col0, col, true);
                if self.remove_comments {
                    self.note(line_base + col, line_base + chars.len());
                    self.pieces.push(("\n".to_owned(), true));
                } else {
                    self.push_source(line_base, &chars, col, chars.len(), false);
                }
                break;
            }
            if has_prefix(&chars, col, &['/', '*'])
                && !has_prefix(&chars, col0, &['f', 'i', 'l', 'e', ':', '/', '/'])
            {
                if self.remove_comments {
                    self.push_source(line_base, &chars, col0, col, false);
                    self.note(line_base + col, line_base + col + 2);
                } else {
                    self.push_source(line_base, &chars, col0, col + 2, false);
                }
                col += 2;
                col0 = col;
                self.in_comment = true;
                continue;
            }
            if has_prefix(&chars, col, &['$', '$']) {
                self.push_source(line_base, &chars, col0, col + 2, true);
                col += 2;
                col0 = col;
                self.in_dollar = true;
                continue;
            }
            if self.delimiter.matches(&chars, col) {
                if self.track_blocks {
                    self.resolve_pending_named_transaction(&chars, col);
                }
                if self.track_blocks {
                    if self.pending == PendingKeyword::Begin {
                        self.pending = PendingKeyword::None;
                        self.pop_block();
                        self.clear_unclosed_start_if_closed();
                    }
                    if self.pending == PendingKeyword::End {
                        self.pending = PendingKeyword::None;
                        self.pop_block();
                    }
                    if self.blocks.iter().any(|block| {
                        matches!(block, Block::Begin | Block::DeclaredProcedure { .. })
                    }) || self.in_declare
                    {
                        self.last_token = ";".to_owned();
                        if !matches!(
                            self.definition_tracker.state,
                            DefinitionState::DeclaredProcedureBodyDeclare { .. }
                        ) {
                            self.definition_tracker.reset();
                        }
                        col += self.delimiter.chars.len();
                        continue;
                    }
                }
                let mut text = chars
                    .get(col0..col)
                    .map(chars_to_string)
                    .unwrap_or_default();
                text.push(';');
                self.note(line_base + col0, line_base + col);
                let delim_end = col + self.delimiter.chars.len();
                self.note(line_base + col, line_base + delim_end);
                self.pieces.push((text, true));
                col = delim_end;
                if chars.get(col) == Some(&'>') {
                    self.note(line_base + col, line_base + col + 1);
                    if let Some((piece, _)) = self.pieces.last_mut() {
                        piece.push('>');
                    }
                    col += 1;
                }
                if rest_is_dash_comment(&chars, col) || rest_is_blank(&chars, col) {
                    if self.remove_comments {
                        self.note(line_base + col, line_base + chars.len());
                    } else {
                        self.push_source(line_base, &chars, col, chars.len(), false);
                    }
                    col = chars.len();
                }
                while chars.get(col).is_some_and(|c| *c == ' ' || *c == '\t') {
                    col += 1;
                }
                self.last_token.clear();
                self.blocks.clear();
                self.in_declare = false;
                self.parenthesis_depth = 0;
                self.in_stage_reference = false;
                self.unclosed_start = None;
                self.pending = PendingKeyword::None;
                self.definition_tracker.reset();
                self.emit_sql();
                col0 = col;
                continue;
            }
            if col == 0 && chars[col] == '!' {
                if !self.pieces.is_empty() {
                    self.emit_sql();
                }
                let text = command_text(line, &self.delimiter.raw);
                self.note(line_base, line_base + chars.len());
                self.emit(StatementKind::Command, (text, Some(false)));
                self.last_token.clear();
                self.pending = PendingKeyword::None;
                self.definition_tracker.reset();
                self.parenthesis_depth = 0;
                break;
            }
            if self.track_blocks
                && let Some(label_end) = block_label_end(&chars, col)
            {
                self.note(line_base + col0, line_base + label_end);
                col = label_end;
                continue;
            }
            if self.track_blocks && chars[col] == '@' {
                self.in_stage_reference = true;
                col += 1;
                continue;
            }
            if self.track_blocks && is_word_start(&chars, col) {
                let word_end = word_end(&chars, col);
                let end = (col + 1..word_end)
                    .find(|&at| self.delimiter.matches(&chars, at))
                    .unwrap_or(word_end);
                self.process_word(&chars[col..end], line_base + col);
                col = end;
                continue;
            }
            if self.track_blocks && !chars[col].is_whitespace() {
                if chars[col] == '(' {
                    self.parenthesis_depth += 1;
                } else if chars[col] == ')' {
                    self.parenthesis_depth = self.parenthesis_depth.saturating_sub(1);
                }
                self.resolve_pending_named_transaction(&chars, col);
                if self.pending == PendingKeyword::End {
                    self.pending = PendingKeyword::None;
                    let _ = self.blocks.pop();
                }
                if self.pending == PendingKeyword::Begin {
                    self.pending = PendingKeyword::None;
                    if matches!(chars[col], ',' | ')') {
                        let _ = self.blocks.pop();
                        self.clear_unclosed_start_if_closed();
                    }
                }
                self.last_token = chars[col].to_string();
            }
            col += 1;
        }
    }

    #[inline]
    fn advance_in_block_comment(
        &mut self,
        line_base: usize,
        chars: &[char],
        col: &mut usize,
        col0: &mut usize,
    ) {
        if has_prefix(chars, *col, &['*', '/']) {
            self.in_comment = false;
            if self.remove_comments {
                self.note(line_base + *col0, line_base + *col + 2);
            } else {
                self.push_source(line_base, chars, *col0, *col + 2, false);
            }
            *col += 2;
            *col0 = *col;
        } else {
            *col += 1;
        }
    }

    #[inline]
    fn advance_in_dollar_quote(
        &mut self,
        line_base: usize,
        chars: &[char],
        col: &mut usize,
        col0: &mut usize,
    ) {
        if has_prefix(chars, *col, &['$', '$']) {
            self.in_dollar = false;
            self.push_source(line_base, chars, *col0, *col + 2, false);
            *col += 2;
            *col0 = *col;
        } else {
            *col += 1;
        }
    }

    #[inline]
    fn advance_in_quote(
        &mut self,
        line_base: usize,
        chars: &[char],
        col: &mut usize,
        col0: &mut usize,
    ) {
        if chars[*col] == '\\'
            && chars
                .get(*col + 1)
                .is_some_and(|next| *next == self.quote_char || *next == '\\')
        {
            *col += 2;
        } else if chars[*col] == self.quote_char {
            let at_end = *col + 1 == chars.len();
            let next_is_quote = chars.get(*col + 1) == Some(&self.quote_char);
            if at_end || !next_is_quote {
                self.in_quote = false;
                self.push_source(line_base, chars, *col0, *col + 1, true);
                *col += 1;
                *col0 = *col;
            } else {
                *col += 2;
            }
        } else {
            *col += 1;
        }
    }

    #[inline]
    fn advance_in_stage_ref(&mut self, chars: &[char], col: &mut usize) {
        if chars[*col].is_whitespace()
            || self.delimiter.matches(chars, *col)
            || matches!(chars[*col], '(' | ')' | ',')
        {
            self.in_stage_reference = false;
            // col not advanced; outer loop re-processes this char in normal mode
        } else {
            if chars[*col] == '"' {
                self.in_quote = true;
                self.quote_char = '"';
            }
            *col += 1;
        }
    }

    fn process_word(&mut self, word_chars: &[char], token_start: usize) {
        let word = chars_to_string(word_chars).to_uppercase();
        if self.pending == PendingKeyword::NamedTransaction {
            self.pending = PendingKeyword::None;
            self.pop_block();
            self.clear_unclosed_start_if_closed();
        }
        let (begin_after_definition_as, declared_procedure_begin, declare_after_definition_as) =
            self.definition_tracker.advance(&word, &self.last_token, self.in_declare, self.parenthesis_depth);
        let statement_start = self.origin_start.unwrap_or(token_start);
        let begin_after_case_expression_branch = word == "BEGIN"
            && matches!(self.last_token.as_str(), "THEN" | "ELSE")
            && self.is_inside_case_expression();
        let begin_after_as_is_a_block =
            begin_after_definition_as || declared_procedure_begin.is_some();
        let begin_after_declare_section =
            self.in_declare && matches!(self.last_token.as_str(), "DECLARE" | ";");
        let end_is_identifier = matches!(self.last_token.as_str(), "AS" | ".");
        let end_closes_case = matches!(
            self.blocks.last(),
            Some(Block::CaseExpression | Block::CaseStatement)
        );
        let end_follows_block_boundary = matches!(
            self.last_token.as_str(),
            ";" | "BEGIN" | "THEN" | "ELSE" | "DO" | "LOOP" | "REPEAT"
        );
        let case_is_statement = matches!(
            self.last_token.as_str(),
            "" | ";" | "BEGIN" | "DO" | "LOOP" | "REPEAT"
        ) || (matches!(self.last_token.as_str(), "THEN" | "ELSE")
            && !self.is_inside_case_expression());
        let closes_compound = self.pending == PendingKeyword::End
            && matches!(
                word.as_str(),
                "IF" | "LOOP" | "FOR" | "WHILE" | "CASE" | "REPEAT"
            );
        if self.pending == PendingKeyword::End {
            self.pending = PendingKeyword::None;
            if !closes_compound || word == "CASE" {
                self.pop_block();
            }
        }
        if self.pending == PendingKeyword::Begin {
            self.pending = PendingKeyword::None;
            if matches!(word.as_str(), "TRANSACTION" | "WORK" | "FROM") {
                self.pop_block();
                self.clear_unclosed_start_if_closed();
            } else if word == "NAME" {
                self.pending = PendingKeyword::NamedTransaction;
            }
        }
        if word == "CASE" && !closes_compound {
            self.blocks.push(if case_is_statement {
                Block::CaseStatement
            } else {
                Block::CaseExpression
            });
        } else if word == "DECLARE"
            && (matches!(self.last_token.as_str(), "" | ";")
                || declare_after_definition_as)
        {
            self.unclosed_start.get_or_insert(statement_start);
            self.in_declare = true;
        } else if word == "BEGIN"
            && !begin_after_case_expression_branch
            && let Some(restore_in_declare) = declared_procedure_begin
        {
            self.unclosed_start.get_or_insert(statement_start);
            self.blocks
                .push(Block::DeclaredProcedure { restore_in_declare });
            self.pending = PendingKeyword::None;
            self.in_declare = false;
        } else if word == "BEGIN"
            && !begin_after_case_expression_branch
            && (self.last_token != "AS" || begin_after_as_is_a_block)
            && (begin_after_declare_section
                || matches!(self.last_token.as_str(), "" | ";")
                || matches!(
                    self.last_token.as_str(),
                    "AS" | "BEGIN" | "DO" | "THEN" | "ELSE" | "LOOP" | "REPEAT"
                ))
        {
            self.unclosed_start.get_or_insert(statement_start);
            self.blocks.push(Block::Begin);
            self.pending = if !self.in_declare { PendingKeyword::Begin } else { PendingKeyword::None };
            self.in_declare = false;
            self.definition_tracker.reset();
        } else if word == "END"
            && !self.blocks.is_empty()
            && !end_is_identifier
            && (end_closes_case || end_follows_block_boundary)
        {
            self.pending = PendingKeyword::End;
        }
        self.last_token = word;
    }


    fn pop_block(&mut self) -> Option<Block> {
        let block = self.blocks.pop()?;
        if let Block::DeclaredProcedure { restore_in_declare } = block {
            self.in_declare = restore_in_declare;
        }
        Some(block)
    }

    fn resolve_pending_named_transaction(&mut self, line: &[char], col: usize) {
        if self.pending != PendingKeyword::NamedTransaction {
            return;
        }
        self.pending = PendingKeyword::None;
        if has_prefix(line, col, &[':', '=']) {
            return;
        }
        self.pop_block();
        self.clear_unclosed_start_if_closed();
    }

    fn is_inside_case_expression(&self) -> bool {
        self.blocks.iter().rev().find_map(|block| match block {
            Block::CaseExpression => Some(true),
            Block::CaseStatement => Some(false),
            Block::Begin | Block::DeclaredProcedure { .. } => None,
        }) == Some(true)
    }

    fn clear_unclosed_start_if_closed(&mut self) {
        if !self.has_unclosed_block() {
            self.unclosed_start = None;
        }
    }

    fn finish_line(&mut self, line_base: usize, line: &[char], col0: usize, col: usize) {
        if self.in_stage_reference && !self.in_quote {
            self.in_stage_reference = false;
        }
        if col0 >= col {
            return;
        }
        if !self.in_comment {
            self.push_source(line_base, line, col0, col, true);
        } else if !self.remove_comments {
            self.push_source(line_base, line, col0, col, false);
        } else {
            self.note(line_base + col0, line_base + col);
        }
    }

    fn finish(&mut self) {
        if self.track_blocks && self.pending == PendingKeyword::End {
            self.pending = PendingKeyword::None;
            self.pop_block();
            self.clear_unclosed_start_if_closed();
        }
        if !self.pieces.is_empty() {
            self.emit_sql();
        }
    }

    fn emit_sql(&mut self) {
        let produced = concatenate(&self.pieces);
        self.emit(StatementKind::Sql, produced);
    }

    fn push_source(
        &mut self,
        line_base: usize,
        line: &[char],
        from: usize,
        to: usize,
        is_statement: bool,
    ) {
        self.note(line_base + from, line_base + to);
        let text = line.get(from..to).map(chars_to_string).unwrap_or_default();
        self.pieces.push((text, is_statement));
    }

    fn note(&mut self, start: usize, end: usize) {
        if start >= end {
            return;
        }
        if self.origin_start.is_none() {
            self.origin_start = Some(start);
        }
        self.origin_end = self.origin_end.max(end);
    }

    fn emit(&mut self, kind: StatementKind, text_and_flag: (String, Option<bool>)) {
        let (text, is_file_transfer) = text_and_flag;
        let start = self.origin_start.unwrap_or(self.origin_end);
        let end = self.origin_end.max(start);
        self.out.push(StatementSpan {
            start,
            end,
            kind,
            is_file_transfer,
            text,
        });
        self.pieces.clear();
        self.origin_start = None;
        self.origin_end = 0;
    }
}

fn is_word_start(line: &[char], col: usize) -> bool {
    is_word_char(line[col]) && (col == 0 || (!is_word_char(line[col - 1]) && line[col - 1] != '$'))
}

fn word_end(line: &[char], mut col: usize) -> usize {
    while line.get(col).is_some_and(|c| is_word_char(*c) || *c == '$') {
        col += 1;
    }
    col
}

fn block_label_end(line: &[char], start: usize) -> Option<usize> {
    if !has_prefix(line, start, &['<', '<']) {
        return None;
    }
    let label_start = start + 2;
    let label_end = word_end(line, label_start);
    if label_end == label_start || !has_prefix(line, label_end, &['>', '>']) {
        return None;
    }
    Some(label_end + 2)
}

fn concatenate(pieces: &[(String, bool)]) -> (String, Option<bool>) {
    let mut joined = String::new();
    let mut is_file_transfer = None;
    for (text, is_statement) in pieces {
        joined.push_str(text);
        if is_file_transfer.is_none() && *is_statement && python_trim(text).chars().count() >= 3 {
            let prefix: String = text.chars().take(3).collect();
            let prefix = prefix.to_uppercase();
            is_file_transfer = Some(prefix == "PUT" || prefix == "GET");
        }
    }
    (python_trim(&joined).to_owned(), is_file_transfer)
}

fn command_text(line: &str, delimiter: &str) -> String {
    let stripped = python_trim(line);
    let without = stripped.strip_suffix(delimiter).unwrap_or(stripped);
    python_trim(without).to_owned()
}

fn chars_to_string(chars: &[char]) -> String {
    chars.iter().collect()
}

fn has_prefix(line: &[char], col: usize, prefix: &[char]) -> bool {
    line.get(col..).is_some_and(|rest| rest.starts_with(prefix))
}

fn is_inline_comment(line: &[char], col: usize) -> bool {
    has_prefix(line, col, &['-', '-']) || has_prefix(line, col, &['/', '/'])
}

fn window_has_scheme(line: &[char], col0: usize, col: usize) -> bool {
    let end = (col + 3).min(line.len());
    let start = col0.min(end);
    line.get(start..end)
        .is_some_and(|window| window.windows(3).any(|w| w == [':', '/', '/']))
}

fn rest_is_dash_comment(line: &[char], col: usize) -> bool {
    let i = skip_python_whitespace(line, col);
    has_prefix(line, i, &['-', '-'])
}

fn rest_is_blank(line: &[char], col: usize) -> bool {
    skip_python_whitespace(line, col) == line.len()
}

fn skip_python_whitespace(line: &[char], mut i: usize) -> usize {
    while line.get(i).is_some_and(|c| is_python_whitespace(*c)) {
        i += 1;
    }
    i
}

/// Python 3 `str.isspace` / `re` `\s`: Unicode `White_Space` plus the four
/// information separators that Python counts and Rust `is_whitespace` does not.
fn is_python_whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{1f}')
}

fn python_trim(text: &str) -> &str {
    text.trim_matches(is_python_whitespace)
}

/// Python 3 `re` `\w` for the delimiter boundary: alphanumeric or `_`.
fn is_word_char(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(sql: &str, options: &SplitOptions) -> Vec<(String, Option<bool>)> {
        split_sql_script(sql, options)
            .expect("delimiter")
            .into_iter()
            .map(|span| (span.text, span.is_file_transfer))
            .collect()
    }

    fn default_texts(sql: &str) -> Vec<(String, Option<bool>)> {
        texts(sql, &SplitOptions::default())
    }

    fn pair(text: &str, flag: Option<bool>) -> (String, Option<bool>) {
        (text.to_owned(), flag)
    }

    #[test]
    fn splits_on_semicolons_outside_quotes_comments_and_dollar_quotes() {
        for (sql, expected) in [
            (
                "select 1; select 2;",
                vec![
                    pair("select 1;", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
            ("select 'a;b';", vec![pair("select 'a;b';", Some(false))]),
            ("select 'a''b';", vec![pair("select 'a''b';", Some(false))]),
            ("select \"a;b\";", vec![pair("select \"a;b\";", Some(false))]),
            (
                "select \"a\"\"b\";",
                vec![pair("select \"a\"\"b\";", Some(false))],
            ),
            ("select 'a\\'b';", vec![pair("select 'a\\'b';", Some(false))]),
            ("select $$a;b$$;", vec![pair("select $$a;b$$;", Some(false))]),
            (
                "select $$\n;$$\n;",
                vec![pair("select $$\n;$$\n;", Some(false))],
            ),
            (
                "select /* c; */ 1;",
                vec![pair("select /* c; */ 1;", Some(false))],
            ),
            (
                "select 1; /*\n; */ select 2;",
                vec![
                    pair("select 1;", Some(false)),
                    pair("/*\n; */ select 2;", Some(false)),
                ],
            ),
            // Quote types and a command together: guards against state leaking across statements.
            (
                "select 'a;b'; select $$x;y$$;\n!quit\n",
                vec![
                    pair("select 'a;b';", Some(false)),
                    pair("select $$x;y$$;", Some(false)),
                    pair("!quit", Some(false)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn unterminated_quote_comment_or_dollar_quote_keeps_the_rest() {
        for (sql, expected) in [
            (
                "select 'unterminated",
                vec![pair("select 'unterminated", Some(false))],
            ),
            ("/* unterminated", vec![pair("/* unterminated", None)]),
            (
                "select $$unterminated",
                vec![pair("select $$unterminated", Some(false))],
            ),
            ("", vec![]),
            // An open quote spans a newline and consumes the rest of the script.
            (
                "select 'a;b\nselect 2;",
                vec![pair("select 'a;b\nselect 2;", Some(false))],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn comments_and_urls() {
        for (sql, expected) in [
            (
                "select 1; -- tail\nselect 2;",
                vec![
                    pair("select 1; -- tail", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
            (
                "select 1; // tail\nselect 2;",
                vec![
                    pair("select 1;", Some(false)),
                    pair("// tail\nselect 2;", Some(false)),
                ],
            ),
            (
                "select s3://bucket/key;",
                vec![pair("select s3://bucket/key;", Some(false))],
            ),
            (
                "select 'https://snowflake.com/path';",
                vec![pair("select 'https://snowflake.com/path';", Some(false))],
            ),
            (
                "file://foo/* not comment */ select 1;",
                vec![pair("file://foo/* not comment */ select 1;", Some(false))],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }

        let removed = SplitOptions {
            remove_comments: true,
            ..SplitOptions::default()
        };
        for (sql, expected) in [
            (
                "select 1; -- c\nselect /*x*/ 2;",
                vec![
                    pair("select 1;", Some(false)),
                    pair("select  2;", Some(false)),
                ],
            ),
            (
                "select 1; /*\n; */ select 2;",
                vec![
                    pair("select 1;", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
            ("/* only */", vec![pair("", None)]),
            (
                "select\nc1,\nc2, -- issue's here?\nc3\nfrom test;",
                vec![pair("select\nc1,\nc2, \nc3\nfrom test;", Some(false))],
            ),
            // Ensure `//` in a bare URL is not treated as a comment when remove_comments is true.
            (
                "select s3://bucket/key;",
                vec![pair("select s3://bucket/key;", Some(false))],
            ),
            // Same check for a URL inside a string literal.
            (
                "select 'https://snowflake.com/path';",
                vec![pair("select 'https://snowflake.com/path';", Some(false))],
            ),
        ] {
            assert_eq!(texts(sql, &removed), expected, "{sql:?}");
        }
    }

    #[test]
    fn commands_put_get_and_custom_delimiter() {
        for (sql, expected) in [
            ("!quit", vec![pair("!quit", Some(false))]),
            (
                "select 1\n!quit\n",
                vec![pair("select 1", Some(false)), pair("!quit", Some(false))],
            ),
            (
                "!set delimiter ;\nselect 1;",
                vec![
                    pair("!set delimiter", Some(false)),
                    pair("select 1;", Some(false)),
                ],
            ),
            ("PUT file://a @s;", vec![pair("PUT file://a @s;", Some(true))]),
            (
                "  get file://a @s;",
                vec![pair("get file://a @s;", Some(true))],
            ),
            (
                "PUTS file://a @s;",
                vec![pair("PUTS file://a @s;", Some(true))],
            ),
            ("/* c */ PUT x;", vec![pair("/* c */ PUT x;", Some(true))]),
            (";", vec![pair(";", None)]),
            (";;", vec![pair(";", None), pair(";", None)]),
            (
                "select 1;> select 2;",
                vec![
                    pair("select 1;>", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }

        let go = SplitOptions {
            delimiter: "GO".to_owned(),
            ..SplitOptions::default()
        };
        for (sql, expected) in [
            (
                "select 1 GO\nselect 2 GO",
                vec![
                    pair("select 1 ;", Some(false)),
                    pair("select 2 ;", Some(false)),
                ],
            ),
            (
                "select 1GO select 2",
                vec![pair("select 1GO select 2", Some(false))],
            ),
            (
                "select $GO x GO",
                vec![pair("select $GO x ;", Some(false))],
            ),
            ("select café GO", vec![pair("select café ;", Some(false))]),
            ("GO", vec![pair(";", None)]),
        ] {
            assert_eq!(texts(sql, &go), expected, "{sql:?}");
        }

        let word = |delimiter: &str| SplitOptions {
            delimiter: delimiter.to_owned(),
            ..SplitOptions::default()
        };
        for (sql, delimiter, expected) in [
            ("AA", "A", vec![pair("A;", None)]),
            ("AAA", "A", vec![pair("AA;", Some(false))]),
            ("AAB", "A", vec![pair("AAB", Some(false))]),
            ("BA", "A", vec![pair("BA", None)]),
            ("BAA", "A", vec![pair("BA;", Some(false))]),
            ("0__", "_", vec![pair("0_;", Some(false))]),
            ("11", "1", vec![pair("1;", None)]),
            ("GGG", "GG", vec![pair("G;", None)]),
            ("éé", "é", vec![pair("é;", None)]),
            ("caféé", "é", vec![pair("café;", Some(false))]),
            ("A A", "A", vec![pair(";", None), pair(";", None)]),
            ("a|b|", "|", vec![pair("a;", None), pair("b;", None)]),
        ] {
            assert_eq!(texts(sql, &word(delimiter)), expected, "{sql:?} delimiter={delimiter:?}");
        }
    }

    #[test]
    fn spans_are_unicode_scalar_offsets() {
        let sql = "select '雪'; select 2;";
        let spans = split_sql_script(sql, &SplitOptions::default()).expect("delimiter");
        assert_eq!(spans.len(), 2);
        assert_eq!(
            scalar_slice(sql, spans[0].start, spans[0].end),
            "select '雪';"
        );
        assert_eq!(scalar_slice(sql, spans[1].start, spans[1].end), "select 2;");
        assert!(spans[0].end < sql.len());
        assert_eq!(spans[0].kind, StatementKind::Sql);
        assert_eq!(spans[1].kind, StatementKind::Sql);
    }

    #[test]
    fn default_sql_text_matches_stripped_source_span() {
        for sql in [
            "select 1; select 2;",
            "  select 1;  ",
            "select 1;\nselect 2;",
            "select 1;\r\nselect 2;",
            "select 1; -- tail\nselect 2;",
            "select 1; // tail\nselect 2;",
            ";;",
            "select 1;> select 2;",
            "   \n!cmd\n",
            "select '雪';",
            "/* only */",
            "-- only\n",
        ] {
            let spans = split_sql_script(sql, &SplitOptions::default()).expect("delimiter");
            let mut prev_end = 0usize;
            for span in &spans {
                assert!(span.start <= span.end, "{sql:?} {span:?}");
                assert!(span.start >= prev_end, "{sql:?} {span:?}");
                prev_end = span.end;
                if span.kind == StatementKind::Sql {
                    let slice = scalar_slice(sql, span.start, span.end);
                    assert_eq!(python_trim(&slice), span.text, "{sql:?}");
                }
            }
        }
    }

    #[test]
    fn empty_delimiter_is_rejected() {
        let options = SplitOptions {
            delimiter: String::new(),
            ..SplitOptions::default()
        };
        assert_eq!(
            split_sql_script("select 1;", &options).unwrap_err(),
            EmptySqlDelimiter
        );
    }

    #[test]
    fn basic_splitting_preserves_whitespace_and_unterminated_final_statements() {
        for (sql, expected) in [
            (
                "SELECT 1 ; SELECT 2 ;",
                vec![
                    pair("SELECT 1 ;", Some(false)),
                    pair("SELECT 2 ;", Some(false)),
                ],
            ),
            (
                "select\t1;\tselect 2;",
                vec![
                    pair("select\t1;", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
            (
                "select 1;\r\nselect 2;\r\n",
                vec![
                    pair("select 1;", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
            (
                "select\n  a,\n  b\nfrom t;",
                vec![pair("select\n  a,\n  b\nfrom t;", Some(false))],
            ),
            (
                "select 'héllo;wörld' as 名前; select 2;",
                vec![
                    pair("select 'héllo;wörld' as 名前;", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
            ("SELECT 1", vec![pair("SELECT 1", Some(false))]),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn multiple_dollar_quotes_and_multiline_strings_keep_internal_delimiters() {
        for (sql, expected) in [
            (
                "select $$a$$, $$b;c$$; select 2;",
                vec![
                    pair("select $$a$$, $$b;c$$;", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
            (
                "select 'a;\nb' as x;\nselect 2;",
                vec![
                    pair("select 'a;\nb' as x;", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn transaction_statements_split_normally() {
        for (sql, expected) in [
            (
                "BEGIN TRANSACTION; INSERT INTO t VALUES (1); COMMIT;",
                vec![
                    pair("BEGIN TRANSACTION;", Some(false)),
                    pair("INSERT INTO t VALUES (1);", Some(false)),
                    pair("COMMIT;", Some(false)),
                ],
            ),
            (
                "BEGIN WORK; SELECT 1; COMMIT;",
                vec![
                    pair("BEGIN WORK;", Some(false)),
                    pair("SELECT 1;", Some(false)),
                    pair("COMMIT;", Some(false)),
                ],
            ),
            (
                "BEGIN; SELECT 1; COMMIT;",
                vec![
                    pair("BEGIN;", Some(false)),
                    pair("SELECT 1;", Some(false)),
                    pair("COMMIT;", Some(false)),
                ],
            ),
            (
                "begin; select 1; commit;",
                vec![
                    pair("begin;", Some(false)),
                    pair("select 1;", Some(false)),
                    pair("commit;", Some(false)),
                ],
            ),
            (
                "BEGIN\nTRANSACTION;\nSELECT 1;\nCOMMIT;",
                vec![
                    pair("BEGIN\nTRANSACTION;", Some(false)),
                    pair("SELECT 1;", Some(false)),
                    pair("COMMIT;", Some(false)),
                ],
            ),
            (
                "BEGIN TRANSACTION NAME t1; SELECT 1; COMMIT;",
                vec![
                    pair("BEGIN TRANSACTION NAME t1;", Some(false)),
                    pair("SELECT 1;", Some(false)),
                    pair("COMMIT;", Some(false)),
                ],
            ),
            (
                "START TRANSACTION; SELECT 1; ROLLBACK;",
                vec![
                    pair("START TRANSACTION;", Some(false)),
                    pair("SELECT 1;", Some(false)),
                    pair("ROLLBACK;", Some(false)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn begin_end_lookalikes_do_not_change_statement_boundaries() {
        for (sql, expected) in [
            (
                "SELECT CASE WHEN a THEN 1 ELSE 2 END FROM t; SELECT 2;",
                vec![
                    pair("SELECT CASE WHEN a THEN 1 ELSE 2 END FROM t;", Some(false)),
                    pair("SELECT 2;", Some(false)),
                ],
            ),
            (
                "SELECT begin_date, end_date, \"END\" FROM t; SELECT 2;",
                vec![
                    pair("SELECT begin_date, end_date, \"END\" FROM t;", Some(false)),
                    pair("SELECT 2;", Some(false)),
                ],
            ),
            (
                "select 1 as begin; select 2;",
                vec![
                    pair("select 1 as begin;", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
            (
                "select 1 as begin\n; select 2;",
                vec![
                    pair("select 1 as begin\n;", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
            (
                "select 1 as begin, 2 as x; select 2;",
                vec![
                    pair("select 1 as begin, 2 as x;", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
            (
                "select 1 as begin from t; select 2;",
                vec![
                    pair("select 1 as begin from t;", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
            (
                "select f(a as begin); select 2;",
                vec![
                    pair("select f(a as begin);", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
            (
                "SELECT CASE WHEN a THEN b ELSE begin END FROM t; SELECT 2;",
                vec![
                    pair(
                        "SELECT CASE WHEN a THEN b ELSE begin END FROM t;",
                        Some(false),
                    ),
                    pair("SELECT 2;", Some(false)),
                ],
            ),
            (
                "select x$begin, y_begin from t; select 2;",
                vec![
                    pair("select x$begin, y_begin from t;", Some(false)),
                    pair("select 2;", Some(false)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn keeps_scripting_blocks_together() {
        for (sql, expected) in [
            (
                "BEGIN RETURN 1; END; SELECT 2;",
                vec![
                    pair("BEGIN RETURN 1; END;", Some(false)),
                    pair("SELECT 2;", Some(false)),
                ],
            ),
            (
                "BEGIN LET y := CASE WHEN TRUE THEN 1 ELSE begin END; RETURN y; END; SELECT 1;",
                vec![
                    pair(
                        "BEGIN LET y := CASE WHEN TRUE THEN 1 ELSE begin END; RETURN y; END;",
                        Some(false),
                    ),
                    pair("SELECT 1;", Some(false)),
                ],
            ),
            (
                "DECLARE x INT; BEGIN RETURN x; END; SELECT 2;",
                vec![
                    pair("DECLARE x INT; BEGIN RETURN x; END;", Some(false)),
                    pair("SELECT 2;", Some(false)),
                ],
            ),
            (
                "CREATE OR ALTER PROCEDURE p() RETURNS INT LANGUAGE SQL AS BEGIN SELECT 1 AS begin ORDER BY 1; RETURN 2; END; SELECT 3;",
                vec![
                    pair(
                        "CREATE OR ALTER PROCEDURE p() RETURNS INT LANGUAGE SQL AS BEGIN SELECT 1 AS begin ORDER BY 1; RETURN 2; END;",
                        Some(false),
                    ),
                    pair("SELECT 3;", Some(false)),
                ],
            ),
            (
                "ALTER TASK t MODIFY AS BEGIN INSERT INTO a VALUES (1); INSERT INTO a VALUES (2); END; SELECT 1;",
                vec![
                    pair(
                        "ALTER TASK t MODIFY AS BEGIN INSERT INTO a VALUES (1); INSERT INTO a VALUES (2); END;",
                        Some(false),
                    ),
                    pair("SELECT 1;", Some(false)),
                ],
            ),
            (
                "CREATE TASK t AS SELECT 1 AS begin ORDER BY 1; BEGIN RETURN 2; END; SELECT 3;",
                vec![
                    pair("CREATE TASK t AS SELECT 1 AS begin ORDER BY 1;", Some(false)),
                    pair("BEGIN RETURN 2; END;", Some(false)),
                    pair("SELECT 3;", Some(false)),
                ],
            ),
            (
                "CREATE TASK t WAREHOUSE = w SCHEDULE = '1 minute' AS BEGIN INSERT INTO a VALUES (1); END; SELECT 1;",
                vec![
                    pair(
                        "CREATE TASK t WAREHOUSE = w SCHEDULE = '1 minute' AS BEGIN INSERT INTO a VALUES (1); END;",
                        Some(false),
                    ),
                    pair("SELECT 1;", Some(false)),
                ],
            ),
            (
                "BEGIN LET x := CASE WHEN TRUE THEN 1 ELSE 2 END; RETURN x; END; SELECT 2;",
                vec![
                    pair(
                        "BEGIN LET x := CASE WHEN TRUE THEN 1 ELSE 2 END; RETURN x; END;",
                        Some(false),
                    ),
                    pair("SELECT 2;", Some(false)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn complete_scripting_block_without_trailing_delimiter_stays_together() {
        assert_eq!(
            default_texts("BEGIN RETURN 1; END"),
            vec![pair("BEGIN RETURN 1; END", Some(false))]
        );
    }

    #[test]
    fn transaction_begin_still_splits_normally() {
        for (sql, expected) in [
            (
                "BEGIN; SELECT 1; COMMIT;",
                vec![
                    pair("BEGIN;", Some(false)),
                    pair("SELECT 1;", Some(false)),
                    pair("COMMIT;", Some(false)),
                ],
            ),
            (
                "BEGIN NAME T1; SELECT 1; COMMIT;",
                vec![
                    pair("BEGIN NAME T1;", Some(false)),
                    pair("SELECT 1;", Some(false)),
                    pair("COMMIT;", Some(false)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn nested_and_compound_blocks_preserve_outer_depth() {
        for (sql, expected) in [
            (
                "BEGIN BEGIN RETURN 1; END; RETURN 2; END; SELECT 3;",
                vec![
                    pair("BEGIN BEGIN RETURN 1; END; RETURN 2; END;", Some(false)),
                    pair("SELECT 3;", Some(false)),
                ],
            ),
            (
                "BEGIN IF TRUE THEN BEGIN RETURN 1; END; END IF; RETURN 2; END; SELECT 3;",
                vec![
                    pair(
                        "BEGIN IF TRUE THEN BEGIN RETURN 1; END; END IF; RETURN 2; END;",
                        Some(false),
                    ),
                    pair("SELECT 3;", Some(false)),
                ],
            ),
            (
                "BEGIN\n  IF TRUE THEN\n    RETURN 1;\n  END\n  IF;\nEND;\nSELECT 2;",
                vec![
                    pair(
                        "BEGIN\n  IF TRUE THEN\n    RETURN 1;\n  END\n  IF;\nEND;",
                        Some(false),
                    ),
                    pair("SELECT 2;", Some(false)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn unclosed_scripting_block_falls_back_to_plain_splitting() {
        assert_eq!(
            default_texts("BEGIN\n  SELECT 1;\nSELECT 2;"),
            vec![
                pair("BEGIN\n  SELECT 1;", Some(false)),
                pair("SELECT 2;", Some(false)),
            ]
        );

        let sql = "SELECT '雪'; BEGIN RETURN 1; END; SELECT 1 AS begin ORDER BY 1;";
        let spans = split_sql_script(sql, &SplitOptions::default()).expect("delimiter");
        assert_eq!(
            spans
                .iter()
                .map(|span| span.text.as_str())
                .collect::<Vec<_>>(),
            vec![
                "SELECT '雪';",
                "BEGIN RETURN 1; END;",
                "SELECT 1 AS begin ORDER BY 1;",
            ]
        );
        for span in spans {
            assert_eq!(
                python_trim(&scalar_slice(sql, span.start, span.end)),
                span.text
            );
        }

        assert_eq!(
            default_texts("<<b>>BEGIN RETURN 1; SELECT 2;"),
            vec![
                pair("<<b>>BEGIN RETURN 1;", Some(false)),
                pair("SELECT 2;", Some(false)),
            ]
        );
    }

    #[test]
    fn dollar_signs_in_identifiers_do_not_start_keywords() {
        let sql = "BEGIN LET s := $$END;$$; SELECT 1 AS end$col; RETURN 2; END; SELECT 3;";
        assert_eq!(
            default_texts(sql),
            vec![
                pair(
                    "BEGIN LET s := $$END;$$; SELECT 1 AS end$col; RETURN 2; END;",
                    Some(false)
                ),
                pair("SELECT 3;", Some(false)),
            ]
        );
    }

    #[test]
    fn command_flush_resets_block_keyword_context() {
        for (sql, expected) in [
            (
                "select 0\n!set x=1\nBEGIN RETURN 1; END;",
                vec![
                    pair("select 0", Some(false)),
                    pair("!set x=1", Some(false)),
                    pair("BEGIN RETURN 1; END;", Some(false)),
                ],
            ),
            (
                "SELECT 1 AS begin ORDER BY 1; SELECT 2;\n!quit\n",
                vec![
                    pair("SELECT 1 AS begin ORDER BY 1;", Some(false)),
                    pair("SELECT 2;", Some(false)),
                    pair("!quit", Some(false)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn nested_case_statement_else_block_preserves_outer_depth() {
        let sql = "BEGIN CASE WHEN TRUE THEN RETURN 1; ELSE BEGIN RETURN 2; END; END CASE; RETURN 3; END; SELECT 4;";
        assert_eq!(
            default_texts(sql),
            vec![
                pair(
                    "BEGIN CASE WHEN TRUE THEN RETURN 1; ELSE BEGIN RETURN 2; END; END CASE; RETURN 3; END;",
                    Some(false)
                ),
                pair("SELECT 4;", Some(false)),
            ]
        );
    }

    #[test]
    fn case_expression_keyword_lookalike_does_not_open_a_nested_block() {
        let sql = "BEGIN SELECT CASE WHEN TRUE THEN begin ELSE 0 END FROM t; END; SELECT 1;";
        assert_eq!(
            default_texts(sql),
            vec![
                pair(
                    "BEGIN SELECT CASE WHEN TRUE THEN begin ELSE 0 END FROM t; END;",
                    Some(false)
                ),
                pair("SELECT 1;", Some(false)),
            ]
        );
    }

    #[test]
    fn create_view_alias_begin_does_not_start_a_scripting_block() {
        let sql = "CREATE VIEW v AS SELECT 1 AS begin ORDER BY 1; SELECT 2;";
        assert_eq!(
            default_texts(sql),
            vec![
                pair(
                    "CREATE VIEW v AS SELECT 1 AS begin ORDER BY 1;",
                    Some(false)
                ),
                pair("SELECT 2;", Some(false)),
            ]
        );
    }

    #[test]
    fn task_column_in_create_table_header_does_not_enable_scripting_body_detection() {
        let sql = "CREATE TABLE v (task NUMBER) AS SELECT 1 AS begin ORDER BY 1; CREATE PROCEDURE p() RETURNS INT LANGUAGE SQL AS BEGIN RETURN 1; END; SELECT 2;";
        assert_eq!(
            default_texts(sql),
            vec![
                pair(
                    "CREATE TABLE v (task NUMBER) AS SELECT 1 AS begin ORDER BY 1;",
                    Some(false)
                ),
                pair(
                    "CREATE PROCEDURE p() RETURNS INT LANGUAGE SQL AS BEGIN RETURN 1; END;",
                    Some(false)
                ),
                pair("SELECT 2;", Some(false)),
            ]
        );
    }

    #[test]
    fn stage_path_keywords_do_not_close_a_scripting_block() {
        let sql = "BEGIN COPY INTO @st/end FROM (SELECT 1); RETURN 2; END; SELECT 3;";
        assert_eq!(
            default_texts(sql),
            vec![
                pair(
                    "BEGIN COPY INTO @st/end FROM (SELECT 1); RETURN 2; END;",
                    Some(false)
                ),
                pair("SELECT 3;", Some(false)),
            ]
        );
    }

    #[test]
    fn multiline_quoted_stage_identifier_keeps_delimiter_inside_reference() {
        let sql = "LIST @\"my\n;stage\"; SELECT 2;";
        assert_eq!(
            default_texts(sql),
            vec![
                pair("LIST @\"my\n;stage\";", Some(false)),
                pair("SELECT 2;", Some(false)),
            ]
        );
    }

    #[test]
    fn labeled_nested_blocks_keep_their_own_scope() {
        let sql = "<<outer>> BEGIN LET x := 1; <<inner>> BEGIN LET y := 2; END inner; RETURN x; END outer; SELECT 3;";
        assert_eq!(
            default_texts(sql),
            vec![
                pair(
                    "<<outer>> BEGIN LET x := 1; <<inner>> BEGIN LET y := 2; END inner; RETURN x; END outer;",
                    Some(false)
                ),
                pair("SELECT 3;", Some(false)),
            ]
        );
    }

    #[test]
    fn cast_as_in_procedure_parameter_default_is_not_body_separator() {
        let sql = "CREATE PROCEDURE p(x INT DEFAULT CAST('1' AS INT)) RETURNS INT LANGUAGE SQL AS BEGIN RETURN x; END; SELECT 2;";
        assert_eq!(
            default_texts(sql),
            vec![
                pair(
                    "CREATE PROCEDURE p(x INT DEFAULT CAST('1' AS INT)) RETURNS INT LANGUAGE SQL AS BEGIN RETURN x; END;",
                    Some(false)
                ),
                pair("SELECT 2;", Some(false)),
            ]
        );
    }

    #[test]
    fn nested_stored_procedure_keeps_outer_declare_scope() {
        for (sql, expected) in [
            (
                "CREATE PROCEDURE p() RETURNS INT LANGUAGE SQL AS DECLARE n PROCEDURE() RETURNS INT AS BEGIN RETURN 1; END; BEGIN RETURN 2; END; SELECT 3;",
                vec![
                    pair(
                        "CREATE PROCEDURE p() RETURNS INT LANGUAGE SQL AS DECLARE n PROCEDURE() RETURNS INT AS BEGIN RETURN 1; END; BEGIN RETURN 2; END;",
                        Some(false),
                    ),
                    pair("SELECT 3;", Some(false)),
                ],
            ),
            (
                "DECLARE n PROCEDURE() RETURNS INT AS DECLARE x INT; BEGIN RETURN 1; END; BEGIN RETURN 2; END; SELECT 3;",
                vec![
                    pair(
                        "DECLARE n PROCEDURE() RETURNS INT AS DECLARE x INT; BEGIN RETURN 1; END; BEGIN RETURN 2; END;",
                        Some(false),
                    ),
                    pair("SELECT 3;", Some(false)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn begin_column_in_declare_query_does_not_open_the_body() {
        let sql = "DECLARE c CURSOR FOR SELECT begin FROM t; BEGIN OPEN c; END; SELECT 3;";
        assert_eq!(
            default_texts(sql),
            vec![
                pair(
                    "DECLARE c CURSOR FOR SELECT begin FROM t; BEGIN OPEN c; END;",
                    Some(false)
                ),
                pair("SELECT 3;", Some(false)),
            ]
        );
    }

    #[test]
    fn alias_after_as_does_not_open_a_nested_block() {
        for (sql, expected) in [
            (
                "BEGIN SELECT 1 AS begin ORDER BY 1; RETURN 2; END; SELECT 3;",
                vec![
                    pair(
                        "BEGIN SELECT 1 AS begin ORDER BY 1; RETURN 2; END;",
                        Some(false),
                    ),
                    pair("SELECT 3;", Some(false)),
                ],
            ),
            (
                "BEGIN SELECT 1 AS end; RETURN 2; END; SELECT 3;",
                vec![
                    pair("BEGIN SELECT 1 AS end; RETURN 2; END;", Some(false)),
                    pair("SELECT 3;", Some(false)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn begin_name_transaction_does_not_open_a_nested_block() {
        let sql = "BEGIN BEGIN NAME T1; COMMIT; RETURN 1; END; SELECT 2;";
        assert_eq!(
            default_texts(sql),
            vec![
                pair("BEGIN BEGIN NAME T1; COMMIT; RETURN 1; END;", Some(false)),
                pair("SELECT 2;", Some(false)),
            ]
        );
    }

    #[test]
    fn repeat_can_precede_a_nested_begin_block() {
        let sql =
            "BEGIN REPEAT BEGIN LET x := 1; END; UNTIL (TRUE) END REPEAT; RETURN 2; END; SELECT 3;";
        assert_eq!(
            default_texts(sql),
            vec![
                pair(
                    "BEGIN REPEAT BEGIN LET x := 1; END; UNTIL (TRUE) END REPEAT; RETURN 2; END;",
                    Some(false)
                ),
                pair("SELECT 3;", Some(false)),
            ]
        );
    }

    #[test]
    fn compound_end_keywords_do_not_close_the_enclosing_block() {
        for loop_body in [
            "FOR i IN 1 TO 3 DO\n    x := x + i;\n  END FOR;",
            "WHILE (x < 3) DO\n    x := x + 1;\n  END WHILE;",
            "LOOP\n    x := x + 1;\n    BREAK;\n  END LOOP;",
            "REPEAT\n    x := x + 1;\n  UNTIL (x > 3)\n  END REPEAT;",
            "CASE (x)\n    WHEN 1 THEN RETURN 'one';\n    ELSE RETURN 'other';\n  END CASE;",
        ] {
            let block = format!("BEGIN\n  LET x INT := 0;\n  {loop_body}\n  RETURN x;\nEND;");
            let sql = format!("{block}\nSELECT 1;");
            assert_eq!(
                default_texts(&sql),
                vec![pair(&block, Some(false)), pair("SELECT 1;", Some(false))],
                "{loop_body:?}"
            );
        }
    }

    #[test]
    fn nested_blocks_can_follow_compound_branch_openers() {
        for body in [
            "IF (TRUE) THEN BEGIN LET y := 1; END; END IF;",
            "IF (FALSE) THEN RETURN 0; ELSE BEGIN LET y := 1; END; END IF;",
            "FOR i IN 1 TO 2 DO BEGIN LET y := i; END; END FOR;",
            "REPEAT BEGIN LET y := 1; END; UNTIL (TRUE) END REPEAT;",
        ] {
            let block = format!("BEGIN {body} RETURN 1; END;");
            let sql = format!("{block} SELECT 1;");
            assert_eq!(
                default_texts(&sql),
                vec![pair(&block, Some(false)), pair("SELECT 1;", Some(false))],
                "{body:?}"
            );
        }
    }

    #[test]
    fn scripting_blocks_preserve_comments_exceptions_and_transaction_syntax() {
        for (sql, expected) in [
            (
                "BEGIN\n  SELECT 1/0;\nEXCEPTION\n  WHEN OTHER THEN\n    RETURN 'error';\nEND;\nSELECT 1;",
                vec![
                    pair(
                        "BEGIN\n  SELECT 1/0;\nEXCEPTION\n  WHEN OTHER THEN\n    RETURN 'error';\nEND;",
                        Some(false),
                    ),
                    pair("SELECT 1;", Some(false)),
                ],
            ),
            (
                "BEGIN BEGIN TRANSACTION; INSERT INTO t VALUES (1); COMMIT; END; SELECT 1;",
                vec![
                    pair(
                        "BEGIN BEGIN TRANSACTION; INSERT INTO t VALUES (1); COMMIT; END;",
                        Some(false),
                    ),
                    pair("SELECT 1;", Some(false)),
                ],
            ),
            (
                "BEGIN\n  LET s := 'END;';\n  -- END;\n  /* END; */\n  RETURN s;\nEND;\nSELECT 1;",
                vec![
                    pair(
                        "BEGIN\n  LET s := 'END;';\n  -- END;\n  /* END; */\n  RETURN s;\nEND;",
                        Some(false),
                    ),
                    pair("SELECT 1;", Some(false)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }

        let sql = "BEGIN -- start\n  RETURN 1; /* done */\nEND;";
        for (remove_comments, expected) in [
            (false, "BEGIN -- start\n  RETURN 1; /* done */\nEND;"),
            (true, "BEGIN \n  RETURN 1; \nEND;"),
        ] {
            let options = SplitOptions {
                remove_comments,
                ..SplitOptions::default()
            };
            assert_eq!(
                texts(sql, &options),
                vec![pair(expected, Some(false))],
                "remove_comments={remove_comments}"
            );
        }
    }

    #[test]
    fn blocks_can_be_lowercase_consecutive_and_followed_by_other_statement_kinds() {
        for (sql, expected) in [
            (
                "begin\n  let x := 1;\nend;\nselect 1;",
                vec![
                    pair("begin\n  let x := 1;\nend;", Some(false)),
                    pair("select 1;", Some(false)),
                ],
            ),
            (
                "BEGIN RETURN 1; END;\nBEGIN RETURN 2; END;\nSELECT 3;",
                vec![
                    pair("BEGIN RETURN 1; END;", Some(false)),
                    pair("BEGIN RETURN 2; END;", Some(false)),
                    pair("SELECT 3;", Some(false)),
                ],
            ),
            (
                "BEGIN RETURN 1; END; BEGIN; SELECT 1; COMMIT;",
                vec![
                    pair("BEGIN RETURN 1; END;", Some(false)),
                    pair("BEGIN;", Some(false)),
                    pair("SELECT 1;", Some(false)),
                    pair("COMMIT;", Some(false)),
                ],
            ),
            (
                "BEGIN RETURN 1; END;\nPUT file:///tmp/a.csv @s;",
                vec![
                    pair("BEGIN RETURN 1; END;", Some(false)),
                    pair("PUT file:///tmp/a.csv @s;", Some(true)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn procedure_execute_as_clause_precedes_its_scripting_body() {
        let sql = "CREATE OR REPLACE PROCEDURE p()\nRETURNS INT LANGUAGE SQL\nEXECUTE AS CALLER\nAS\nBEGIN\n  RETURN 1;\nEND;\nCALL p();";
        assert_eq!(
            default_texts(sql),
            vec![
                pair(
                    "CREATE OR REPLACE PROCEDURE p()\nRETURNS INT LANGUAGE SQL\nEXECUTE AS CALLER\nAS\nBEGIN\n  RETURN 1;\nEND;",
                    Some(false)
                ),
                pair("CALL p();", Some(false)),
            ]
        );
    }

    #[test]
    fn declare_alias_does_not_start_a_declare_section() {
        for (sql, expected) in [
            (
                "SELECT 1 AS declare; BEGIN RETURN 2; END;",
                vec![
                    pair("SELECT 1 AS declare;", Some(false)),
                    pair("BEGIN RETURN 2; END;", Some(false)),
                ],
            ),
            (
                "BEGIN SELECT 1 AS declare; RETURN 2; END; SELECT 3;",
                vec![
                    pair("BEGIN SELECT 1 AS declare; RETURN 2; END;", Some(false)),
                    pair("SELECT 3;", Some(false)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn definition_inside_scripting_block_keeps_its_body_together() {
        for (sql, expected) in [
            (
                "BEGIN CREATE PROCEDURE p() RETURNS INT LANGUAGE SQL AS BEGIN RETURN 1; END; RETURN 2; END; SELECT 3;",
                vec![
                    pair(
                        "BEGIN CREATE PROCEDURE p() RETURNS INT LANGUAGE SQL AS BEGIN RETURN 1; END; RETURN 2; END;",
                        Some(false),
                    ),
                    pair("SELECT 3;", Some(false)),
                ],
            ),
            (
                "BEGIN CREATE TASK t AS BEGIN SELECT 1; END; END; SELECT 2;",
                vec![
                    pair("BEGIN CREATE TASK t AS BEGIN SELECT 1; END; END;", Some(false)),
                    pair("SELECT 2;", Some(false)),
                ],
            ),
        ] {
            assert_eq!(default_texts(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn task_when_cast_as_type_does_not_trigger_body_begin() {
        let sql = "CREATE TASK child AFTER parent WHEN CAST(SYSTEM$GET_PREDECESSOR_RETURN_VALUE('parent') AS BOOLEAN) AS BEGIN SELECT 1; SELECT 2; END;";
        assert_eq!(
            default_texts(sql),
            vec![pair(
                "CREATE TASK child AFTER parent WHEN CAST(SYSTEM$GET_PREDECESSOR_RETURN_VALUE('parent') AS BOOLEAN) AS BEGIN SELECT 1; SELECT 2; END;",
                Some(false),
            )]
        );
    }


    fn scalar_slice(sql: &str, start: usize, end: usize) -> String {
        sql.chars().skip(start).take(end - start).collect()
    }
}
