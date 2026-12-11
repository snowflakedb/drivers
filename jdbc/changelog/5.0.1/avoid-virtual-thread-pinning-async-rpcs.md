---
category: bugfix
---
- Fixed virtual thread carrier pinning while awaiting asynchronous JDBC RPCs by parking on a `CompletableFuture` in Java instead of blocking inside JNI. (snowflakedb/drivers#3919)
