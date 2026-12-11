//! XP-mode PUT/GET against a host that leaves `list_stage_files` null: the
//! driver lists with `ls` through `execute_query` and maps the names back onto
//! the stage the user wrote. Own binary because the process-wide C
//! registration is write-once. XP hosts exist only on Linux.

#[path = "common/crypto_provider.rs"]
mod crypto_provider;

#[cfg(not(target_os = "linux"))]
#[path = "xp_backend/link_sf_core.rs"]
mod link_sf_core;

#[cfg(target_os = "linux")]
#[path = "xp_backend/fake_host.rs"]
mod fake_host;
#[cfg(target_os = "linux")]
#[path = "xp_backend/fixtures.rs"]
mod fixtures;

#[cfg(target_os = "linux")]
use std::collections::HashMap;

#[cfg(target_os = "linux")]
use sf_core::apis::database_driver_v1::{
    DatabaseDriverV1, ErrorKind, Handle, StageTransferOptions,
};
#[cfg(target_os = "linux")]
use sf_core::xp_backend::BackendError;
#[cfg(target_os = "linux")]
use sf_core::xp_backend::ffi::sf_core_register_xp_backend;

#[cfg(target_os = "linux")]
use fake_host::{HostState, callbacks_for};
#[cfg(target_os = "linux")]
use fixtures::{SELECT_ONE_RESPONSE, SESSION_INFO, set_running_inside_xp};

/// An `ls` response reporting `names`.
#[cfg(target_os = "linux")]
fn ls_response(names: &[&str]) -> String {
    let rows: Vec<String> = names
        .iter()
        .map(|name| format!(r#"["{name}", "3", "md5", "Thu, 1 Jan 2026 00:00:00 GMT"]"#))
        .collect();
    format!(
        r#"{{
    "data": {{
        "rowtype": [
            {{"name": "name", "type": "text", "length": 1024, "scale": null,
             "precision": null, "nullable": false}},
            {{"name": "size", "type": "fixed", "length": null, "scale": 0,
             "precision": 38, "nullable": false}},
            {{"name": "md5", "type": "text", "length": 64, "scale": null,
             "precision": null, "nullable": false}},
            {{"name": "last_modified", "type": "text", "length": 64, "scale": null,
             "precision": null, "nullable": false}}
        ],
        "rowset": [{rows}],
        "total": {total},
        "queryId": "01b2c3d4-0000-0000-0000-000000000101",
        "queryResultFormat": "json"
    }},
    "code": null,
    "message": null,
    "success": true
}}"#,
        rows = rows.join(","),
        total = names.len()
    )
}

/// A `desc stage` response whose URL property is `url_json`, or at the default
/// for an internal stage when `url_json` is empty.
#[cfg(target_os = "linux")]
fn desc_stage_response(url_json: &str) -> String {
    let url_json = url_json.replace('"', r#"\""#);
    format!(
        r#"{{
    "data": {{
        "rowtype": [
            {{"name": "parent_property", "type": "text", "length": 256, "scale": null,
             "precision": null, "nullable": false}},
            {{"name": "property", "type": "text", "length": 256, "scale": null,
             "precision": null, "nullable": false}},
            {{"name": "property_type", "type": "text", "length": 256, "scale": null,
             "precision": null, "nullable": false}},
            {{"name": "property_value", "type": "text", "length": 256, "scale": null,
             "precision": null, "nullable": false}},
            {{"name": "property_default", "type": "text", "length": 256, "scale": null,
             "precision": null, "nullable": false}}
        ],
        "rowset": [["STAGE_LOCATION", "URL", "String", "{url_json}", ""]],
        "total": 1,
        "queryId": "01b2c3d4-0000-0000-0000-000000000102",
        "queryResultFormat": "json"
    }},
    "code": null,
    "message": null,
    "success": true
}}"#
    )
}

#[cfg(target_os = "linux")]
struct Fixture {
    driver: DatabaseDriverV1,
    conn: Handle,
    host: &'static HostState,
}

#[cfg(target_os = "linux")]
impl Fixture {
    /// The SQL the host ran since the `mark`-th recorded call.
    fn queries_since(&self, mark: usize) -> Vec<String> {
        self.host.calls()[mark..]
            .iter()
            .filter(|call| call.operation == "execute_query")
            .filter_map(|call| call.subject.clone())
            .collect()
    }

    async fn get(&self, stage_location: &str) -> Result<tempfile::TempDir, ErrorKind> {
        let dir = tempfile::tempdir().expect("tempdir");
        self.get_into(stage_location, &dir)
            .await
            .map_err(|err| err.kind())?;
        Ok(dir)
    }

    async fn get_into(
        &self,
        stage_location: &str,
        dir: &tempfile::TempDir,
    ) -> Result<(), sf_core::apis::database_driver_v1::ApiError> {
        self.driver
            .connection_stage_download(
                None,
                self.conn,
                stage_location.to_string(),
                dir.path().display().to_string(),
                StageTransferOptions::default(),
            )
            .await
            .map(|_| ())
    }

    async fn put_no_overwrite(&self, local: &str, stage_location: &str) {
        self.driver
            .connection_stage_upload(
                None,
                self.conn,
                local.to_string(),
                stage_location.to_string(),
                StageTransferOptions::new([
                    ("AUTO_COMPRESS".to_string(), "FALSE".to_string()),
                    ("OVERWRITE".to_string(), "FALSE".to_string()),
                ]),
            )
            .await
            .expect("PUT with OVERWRITE=FALSE must succeed");
    }
}

#[cfg(target_os = "linux")]
fn read(dir: &tempfile::TempDir, name: &str) -> Vec<u8> {
    std::fs::read(dir.path().join(name)).unwrap_or_else(|e| panic!("{name} must be written: {e}"))
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_host_without_list_stage_files_gets_the_listing_through_ls() {
    set_running_inside_xp();
    let driver = DatabaseDriverV1::new();

    let host = HostState::leaked();
    let mut callbacks = callbacks_for(host);
    callbacks.list_stage_files = None;
    assert_eq!(unsafe { sf_core_register_xp_backend(&callbacks) }, 0);

    host.set_session_info(SESSION_INFO);
    host.set_query_response(SELECT_ONE_RESPONSE);

    let db = driver.database_new();
    driver.database_init(db).expect("database handle");
    let conn = driver.connection_new();
    driver
        .connection_set_options(conn, HashMap::new(), false, None)
        .await
        .expect("host-backend placeholders should satisfy option validation");
    driver
        .connection_init(None, conn, db)
        .await
        .expect("connection_init should authenticate through the host");

    let fixture = Fixture { driver, conn, host };
    named_internal_stage(&fixture).await;
    external_stage(&fixture).await;
    user_and_table_stages(&fixture).await;
    failed_desc_lists_the_stage_as_internal(&fixture).await;
    failed_ls_keeps_its_error_code(&fixture).await;
    backslash_in_the_stage_path(&fixture).await;
    multi_file_put_checks_each_target(&fixture).await;
    get_with_pattern(&fixture).await;

    assert_eq!(
        host.operation_count("list_stage_files"),
        0,
        "a null callback must never be called"
    );
}

#[cfg(target_os = "linux")]
async fn named_internal_stage(fixture: &Fixture) {
    let host = fixture.host;
    host.set_query_response_for(
        "ls '@db.sch.MyStage/get'",
        ls_response(&["mystage/get/a.csv", "mystage/get/b.csv"]),
    );
    host.set_query_response_for(
        "ls '@db.sch.MyStage/get/a.csv'",
        ls_response(&["mystage/get/a.csv"]),
    );
    host.set_query_response_for("ls '@db.sch.MyStage/get/c.csv'", ls_response(&[]));
    host.set_query_response_for("desc stage db.sch.MyStage", desc_stage_response(""));

    let mark = host.call_count();
    host.set_stream_body("@db.sch.MyStage/get/a.csv", b"aaa".to_vec());
    host.set_stream_body("@db.sch.MyStage/get/b.csv", b"bbb".to_vec());
    let get_dir = fixture
        .get("@db.sch.MyStage/get")
        .await
        .expect("GET should list through ls and download through the host");
    assert_eq!(read(&get_dir, "a.csv"), b"aaa");
    assert_eq!(read(&get_dir, "b.csv"), b"bbb");
    assert_eq!(
        fixture.queries_since(mark),
        ["ls '@db.sch.MyStage/get'", "desc stage db.sch.MyStage"]
    );

    let put_dir = tempfile::tempdir().expect("tempdir");
    let existing = put_dir.path().join("a.csv");
    std::fs::write(&existing, b"aaa").expect("write temp file");
    let uploads_before = host.operation_count("upload_stream");
    let mark = host.call_count();
    fixture
        .put_no_overwrite(&existing.display().to_string(), "@db.sch.MyStage/get")
        .await;
    assert_eq!(
        host.operation_count("upload_stream"),
        uploads_before,
        "the file ls reports must not be uploaded again"
    );
    assert_eq!(
        fixture.queries_since(mark),
        [
            "ls '@db.sch.MyStage/get/a.csv'",
            "desc stage db.sch.MyStage"
        ]
    );

    let new_file = put_dir.path().join("c.csv");
    std::fs::write(&new_file, b"ccc").expect("write temp file");
    fixture
        .put_no_overwrite(&new_file.display().to_string(), "@db.sch.MyStage/get")
        .await;
    assert_eq!(
        host.uploaded_blob("@db.sch.MyStage/get/c.csv")
            .map(|(bytes, _)| bytes),
        Some(b"ccc".to_vec())
    );
}

#[cfg(target_os = "linux")]
async fn external_stage(fixture: &Fixture) {
    let host = fixture.host;
    host.set_query_response_for(
        "ls '@ext/dir'",
        ls_response(&[
            "s3://bucket/root/dir/a.csv",
            "s3://bucket/root/dir/sub/b.csv",
        ]),
    );
    host.set_query_response_for(
        "desc stage ext",
        desc_stage_response(r#"["s3://bucket/root/"]"#),
    );
    host.set_stream_body("@ext/dir/a.csv", b"ext-a".to_vec());
    host.set_stream_body("@ext/dir/sub/b.csv", b"ext-b".to_vec());

    let mark = host.call_count();
    let dir = fixture
        .get("@ext/dir")
        .await
        .expect("names under the stage URL map back onto the stage");
    assert_eq!(read(&dir, "a.csv"), b"ext-a");
    assert_eq!(read(&dir, "b.csv"), b"ext-b");
    assert_eq!(
        fixture.queries_since(mark),
        ["ls '@ext/dir'", "desc stage ext"]
    );
}

#[cfg(target_os = "linux")]
async fn user_and_table_stages(fixture: &Fixture) {
    let host = fixture.host;
    host.set_query_response_for("ls '@~/u'", ls_response(&["u/a.csv", "~/u/b.csv"]));
    host.set_query_response_for("ls '@%t/x'", ls_response(&["x/c.csv"]));
    host.set_stream_body("@~/u/a.csv", b"user-a".to_vec());
    host.set_stream_body("@~/u/b.csv", b"user-b".to_vec());
    host.set_stream_body("@%t/x/c.csv", b"table-c".to_vec());

    let mark = host.call_count();
    let user = fixture.get("@~/u").await.expect("user-stage GET");
    assert_eq!(read(&user, "a.csv"), b"user-a");
    assert_eq!(read(&user, "b.csv"), b"user-b");
    let table = fixture.get("@%t/x").await.expect("table-stage GET");
    assert_eq!(read(&table, "c.csv"), b"table-c");
    assert_eq!(
        fixture.queries_since(mark),
        ["ls '@~/u'", "ls '@%t/x'"],
        "user and table stages have no URL to describe"
    );
}

#[cfg(target_os = "linux")]
async fn failed_desc_lists_the_stage_as_internal(fixture: &Fixture) {
    let host = fixture.host;
    host.set_query_response_for("ls '@nodesc/d'", ls_response(&["nodesc/d/a.csv"]));
    host.fail_next_query_for(
        "desc stage nodesc",
        3001,
        "Insufficient privileges to operate on stage 'NODESC'",
    );
    host.set_stream_body("@nodesc/d/a.csv", b"nodesc-a".to_vec());

    let dir = fixture
        .get("@nodesc/d")
        .await
        .expect("a desc failure must not fail the listing");
    assert_eq!(read(&dir, "a.csv"), b"nodesc-a");
}

#[cfg(target_os = "linux")]
async fn failed_ls_keeps_its_error_code(fixture: &Fixture) {
    fixture.host.fail_next_query_for(
        "ls '@db.sch.Missing",
        2003,
        "Stage 'DB.SCH.MISSING' does not exist or not authorized.",
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let err = fixture
        .get_into("@db.sch.Missing/x", &dir)
        .await
        .expect_err("a failed ls must fail the GET");
    assert_eq!(err.kind(), ErrorKind::QueryFailed);
    let backend_error =
        std::iter::successors(Some(&err as &(dyn std::error::Error + 'static)), |e| {
            e.source()
        })
        .find_map(|e| e.downcast_ref::<BackendError>())
        .expect("the GET error must carry the listing's BackendError");
    assert_eq!(backend_error.code, 2003);
}

#[cfg(target_os = "linux")]
async fn backslash_in_the_stage_path(fixture: &Fixture) {
    let host = fixture.host;
    host.set_query_response_for(r"ls '@st/a\\'", ls_response(&[]));
    let mark = host.call_count();
    assert_eq!(
        fixture.get(r"@st/a\").await.err(),
        Some(ErrorKind::RemoteFileNotFound)
    );
    assert_eq!(
        fixture.queries_since(mark),
        [r"ls '@st/a\\'", "desc stage st"]
    );
}

#[cfg(target_os = "linux")]
async fn multi_file_put_checks_each_target(fixture: &Fixture) {
    let host = fixture.host;
    host.set_query_response_for("ls '@~/put/", ls_response(&[]));
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("a.csv"), b"put-a").expect("write temp file");
    std::fs::write(dir.path().join("b.csv"), b"put-b").expect("write temp file");

    let mark = host.call_count();
    fixture
        .put_no_overwrite(&format!("{}/*.csv", dir.path().display()), "@~/put")
        .await;
    let mut queries = fixture.queries_since(mark);
    queries.sort();
    assert_eq!(queries, ["ls '@~/put/a.csv'", "ls '@~/put/b.csv'"]);
    assert_eq!(
        host.uploaded_blob("@~/put/a.csv").map(|(bytes, _)| bytes),
        Some(b"put-a".to_vec())
    );
    assert_eq!(
        host.uploaded_blob("@~/put/b.csv").map(|(bytes, _)| bytes),
        Some(b"put-b".to_vec())
    );
}

#[cfg(target_os = "linux")]
async fn get_with_pattern(fixture: &Fixture) {
    let host = fixture.host;
    host.set_query_response_for(
        r"ls '@pat/dir' PATTERN = '.*a\.csv'",
        ls_response(&["pat/dir/a.csv"]),
    );
    host.set_stream_body("@pat/dir/a.csv", b"pat-a".to_vec());

    let mark = host.call_count();
    let dir = tempfile::tempdir().expect("tempdir");
    fixture
        .driver
        .connection_stage_download(
            None,
            fixture.conn,
            "@pat/dir".to_string(),
            dir.path().display().to_string(),
            StageTransferOptions::new([("PATTERN".to_string(), r"'.*a\.csv'".to_string())]),
        )
        .await
        .expect("GET with PATTERN should list through ls");
    assert_eq!(read(&dir, "a.csv"), b"pat-a");
    assert_eq!(
        fixture.queries_since(mark),
        [r"ls '@pat/dir' PATTERN = '.*a\.csv'", "desc stage pat"],
        "the pattern reaches the server's ls as written"
    );
}
