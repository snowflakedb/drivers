#ifndef DATABASE_CLEANUP_HPP
#define DATABASE_CLEANUP_HPP

#include <cctype>
#include <cstdint>
#include <random>
#include <sstream>
#include <string>

#include "Connection.hpp"

inline std::string unique_ident(const char* prefix) {
  std::random_device rd;
  std::mt19937_64 gen(rd());
  std::uniform_int_distribution<uint64_t> dist(0, UINT64_MAX);
  std::stringstream ss;
  ss << prefix;
  constexpr char hex[] = "0123456789abcdef";
  for (int i = 0; i < 8; ++i) {
    const auto v = static_cast<uint8_t>(dist(gen) & 0xFF);
    ss << hex[(v >> 4) & 0x0F] << hex[v & 0x0F];
  }
  std::string name = ss.str();
  for (char& ch : name) {
    ch = static_cast<char>(std::toupper(static_cast<unsigned char>(ch)));
  }
  return name;
}

struct DropDatabase {
  Connection& conn;
  std::string original;
  std::string name;
  ~DropDatabase() {
    if (!original.empty()) {
      conn.try_execute("USE DATABASE " + original);
    }
    conn.try_execute("DROP DATABASE IF EXISTS " + name);
  }
};

#endif  // DATABASE_CLEANUP_HPP
