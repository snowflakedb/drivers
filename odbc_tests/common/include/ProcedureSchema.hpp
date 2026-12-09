#ifndef PROCEDURE_SCHEMA_HPP
#define PROCEDURE_SCHEMA_HPP

#include <cstdint>
#include <random>
#include <string>

#include <catch2/catch_test_macros.hpp>

#include "Connection.hpp"

// The schema name is an uppercase ASCII identifier with no '_' or '%', so
// SQLProcedureColumns matches it exactly whether a driver treats
// procedure_schema as an identifier or as a LIKE pattern. Names from the
// shared Schema helper contain '_'.
//
// Switches `conn`'s active schema to the created schema and drops it on
// destruction without restoring the previous schema, so callers use a
// dedicated connection.
class ProcedureSchema {
 public:
  ProcedureSchema(Connection& conn, const std::string& prefix) : conn_(conn) {
    validate_prefix(prefix);
    name_ = make_name(prefix);
    drop_sql_ = "DROP SCHEMA IF EXISTS " + name_ + " CASCADE";
    conn_.execute("CREATE SCHEMA " + name_);
    try {
      conn_.execute("USE SCHEMA " + name_);
    } catch (...) {
      conn_.try_execute(drop_sql_);
      throw;
    }
  }

  ~ProcedureSchema() noexcept { conn_.try_execute(drop_sql_); }

  ProcedureSchema(const ProcedureSchema&) = delete;
  ProcedureSchema& operator=(const ProcedureSchema&) = delete;

  const std::string& name() const { return name_; }

 private:
  static void validate_prefix(const std::string& prefix) {
    REQUIRE(!prefix.empty());
    const bool starts_with_upper = prefix[0] >= 'A' && prefix[0] <= 'Z';
    REQUIRE(starts_with_upper);
    for (const char c : prefix) {
      const bool valid = (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9');
      REQUIRE(valid);
    }
  }

  static std::string make_name(const std::string& prefix) {
    std::random_device rd;
    const std::uint64_t suffix = (static_cast<std::uint64_t>(rd()) << 32) | rd();
    const std::string name = prefix + "X" + std::to_string(suffix);
    REQUIRE(name.size() <= 255);
    return name;
  }

  Connection& conn_;
  std::string name_;
  std::string drop_sql_;
};

#endif  // PROCEDURE_SCHEMA_HPP
