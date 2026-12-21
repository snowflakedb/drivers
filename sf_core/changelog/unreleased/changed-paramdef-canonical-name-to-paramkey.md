---
category: internal
---

- Changed `ParamDef::canonical_name` and the param registry's canonical-name lookups to use the typed `ParamKey` instead of `&'static str`. (snowflakedb/drivers#4325)
- Changed the `Settings` trait, `ParamStore::insert`, and the config parsing helpers to take `ParamKey`, leaving `ParamStore::get_any`/`insert_any` for keys known only at runtime. (snowflakedb/drivers#4325)
