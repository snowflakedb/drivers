#ifndef EXTERNAL_BROWSER_TEST_HELPERS_HPP
#define EXTERNAL_BROWSER_TEST_HELPERS_HPP

#ifdef _WIN32
#include <winsock2.h>
#else
#include <sys/socket.h>
#include <unistd.h>

#include <arpa/inet.h>
#include <netinet/in.h>
#endif

#include <picojson.h>

#include <atomic>
#include <chrono>
#include <cstdint>
#include <exception>
#include <mutex>
#include <sstream>
#include <stdexcept>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#include "WiremockClient.hpp"
#include "test_setup.hpp"

namespace external_browser_test {

#ifdef _WIN32
using socket_t = SOCKET;
constexpr socket_t kInvalidSocket = INVALID_SOCKET;
inline void close_socket(socket_t sock) { ::closesocket(sock); }
#else
using socket_t = int;
constexpr socket_t kInvalidSocket = -1;
inline void close_socket(socket_t sock) { ::close(sock); }
#endif

class ScopedSocket {
 public:
  explicit ScopedSocket(socket_t sock) : sock_(sock) {}
  ~ScopedSocket() {
    if (sock_ != kInvalidSocket) {
      close_socket(sock_);
    }
  }

  ScopedSocket(const ScopedSocket&) = delete;
  ScopedSocket& operator=(const ScopedSocket&) = delete;

  socket_t get() const { return sock_; }

 private:
  socket_t sock_;
};

inline std::string get_external_browser_connection_string(const WiremockClient& wm,
                                                          const std::string& user = "test_user") {
  std::ostringstream ss;
  configure_driver_string(ss);
  ss << "SERVER=localhost;";
  ss << "PORT=" << wm.port() << ";";
  ss << "ACCOUNT=testaccount;";
  ss << "UID=" << user << ";";
  ss << "AUTHENTICATOR=EXTERNALBROWSER;";
  ss << "CLIENT_STORE_TEMPORARY_CREDENTIAL=false;";
  ss << "SSL=off;";
  return ss.str();
}

/// Outcome of a browser callback. `delivered` is true when the callback listener
/// answered the token with `HTTP/1.1 200`. `error` holds the failure text when the
/// callback failed, and is empty otherwise.
struct BrowserCallbackResult {
  bool delivered = false;
  std::string error;
};

/// Polls WireMock until the `index`-th authenticator-request is journaled, reads
/// the redirect port from its body, and writes `token` to sf_core's localhost
/// callback listener. Returns true when the listener answers with `HTTP/1.1 200`.
/// Returns false without writing when `connect_done` is set before the request is
/// seen. Throws when the request body is malformed, when the listener refuses the
/// connection, when it closes without answering or answers with another status, or
/// when `timeout_ms` (60 s by default) passes with no such request and `connect_done`
/// still unset. When `journal_mutex` is given, each WireMock admin query holds it.
inline bool simulate_browser_callback(const WiremockClient& wm, const std::string& token,
                                      const std::atomic<bool>& connect_done, int timeout_ms = 60000, size_t index = 0,
                                      std::mutex* journal_mutex = nullptr) {
  auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeout_ms);
  std::string last_admin_error;
  while (!connect_done.load() && std::chrono::steady_clock::now() < deadline) {
    std::vector<picojson::value> requests;
    try {
      if (journal_mutex) {
        std::lock_guard<std::mutex> lock(*journal_mutex);
        requests = wm.find_requests("/session/authenticator-request.*");
      } else {
        requests = wm.find_requests("/session/authenticator-request.*");
      }
    } catch (const std::runtime_error& e) {
      // Transient empty WireMock admin body under ctest -j. Keep polling.
      last_admin_error = e.what();
      std::this_thread::sleep_for(std::chrono::milliseconds(200));
      continue;
    }
    if (requests.size() > index) {
      const auto& req_obj = requests[index].get<picojson::object>();
      auto body_it = req_obj.find("body");
      if (body_it == req_obj.end() || !body_it->second.is<std::string>()) {
        throw std::runtime_error("authenticator-request has no body string");
      }

      picojson::value body_json;
      std::string err = picojson::parse(body_json, body_it->second.get<std::string>());
      if (!err.empty()) {
        throw std::runtime_error("Failed to parse authenticator-request body: " + err);
      }

      auto port_str = body_json.get<picojson::object>()["data"]
                          .get<picojson::object>()["BROWSER_MODE_REDIRECT_PORT"]
                          .get<std::string>();
      int port = std::stoi(port_str);

#ifdef _WIN32
      WSADATA wsa_data;
      WSAStartup(MAKEWORD(2, 2), &wsa_data);
      ScopedSocket sock(::socket(AF_INET, SOCK_STREAM, IPPROTO_TCP));
#else
      ScopedSocket sock(::socket(AF_INET, SOCK_STREAM, 0));
#endif
      if (sock.get() == kInvalidSocket) {
        throw std::runtime_error("Failed to create socket for the browser callback");
      }

      sockaddr_in addr{};
      addr.sin_family = AF_INET;
      addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
      addr.sin_port = htons(static_cast<uint16_t>(port));

      if (::connect(sock.get(), reinterpret_cast<sockaddr*>(&addr), sizeof(addr)) < 0) {
        throw std::runtime_error("Failed to connect to callback listener on port " + port_str);
      }

      std::string http_request = "GET /?token=" + token + " HTTP/1.1\r\nHost: localhost\r\n\r\n";
      char buf[4096];
#ifdef _WIN32
      const int sent = ::send(sock.get(), http_request.c_str(), static_cast<int>(http_request.size()), 0);
      const int received = ::recv(sock.get(), buf, sizeof(buf), 0);
#else
      const ssize_t sent = ::send(sock.get(), http_request.c_str(), http_request.size(), 0);
      const ssize_t received = ::recv(sock.get(), buf, sizeof(buf), 0);
#endif
      if (sent < 0) {
        throw std::runtime_error("Failed to write the token to the callback listener");
      }
      if (received <= 0) {
        throw std::runtime_error("Callback listener closed the connection without answering");
      }
      const std::string reply(buf, static_cast<size_t>(received));
      if (reply.compare(0, 12, "HTTP/1.1 200") != 0) {
        throw std::runtime_error("Callback listener answered: " + reply.substr(0, reply.find("\r\n")));
      }
      return true;
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(200));
  }
  if (connect_done.load()) {
    return false;
  }
  throw std::runtime_error("authenticator-request never arrived at WireMock within " + std::to_string(timeout_ms) +
                           " ms (last admin error: " + (last_admin_error.empty() ? "none" : last_admin_error) + ")");
}

/// Runs `simulate_browser_callback` and records the outcome in `callback`. It never
/// throws, so it can be the body of a `std::thread`. Callers join the thread and then
/// read `callback`.
inline void run_browser_callback(const WiremockClient& wm, const std::string& token,
                                 const std::atomic<bool>& connect_done, BrowserCallbackResult& callback,
                                 size_t index = 0, std::mutex* journal_mutex = nullptr) {
  try {
    callback.delivered = simulate_browser_callback(wm, token, connect_done, 60000, index, journal_mutex);
  } catch (const std::exception& e) {
    callback.error = e.what();
  } catch (...) {
    callback.error = "unknown callback failure";
  }
}

/// Text for a callback outcome in test diagnostics: the recorded failure, or "none"
/// when there is none. "none" is qualified when no authenticator-request was seen.
inline std::string callback_error_text(const BrowserCallbackResult& callback) {
  if (!callback.error.empty()) return callback.error;
  if (callback.delivered) return "none";
  return "none (no authenticator-request seen before connect returned)";
}

/// Runs `connect` on the calling thread with `run_browser_callback` on a second
/// thread, joins the callback thread, and returns the value of `connect`. The
/// callback outcome goes into `callback`. A callback failure never replaces the
/// connect result, so callers check `callback.delivered` to confirm the callback
/// reached the listener. Exceptions thrown by `connect` propagate after the join.
/// The callback thread stops polling once `connect` returns or throws, so a
/// connect that fails before the authenticator-request does not wait for the poll
/// timeout.
template <typename ConnectFn>
auto connect_with_browser_callback(const WiremockClient& wm, const std::string& token, ConnectFn&& connect,
                                   BrowserCallbackResult& callback) {
  std::atomic<bool> connect_done{false};
  std::thread callback_thread(
      [&wm, token, &connect_done, &callback]() { run_browser_callback(wm, token, connect_done, callback); });
  struct JoinGuard {
    std::atomic<bool>& connect_done;
    std::thread& thread;
    ~JoinGuard() {
      connect_done = true;
      if (thread.joinable()) thread.join();
    }
  } join_guard{connect_done, callback_thread};

  auto ret = std::forward<ConnectFn>(connect)();
  connect_done = true;
  callback_thread.join();
  return ret;
}

}  // namespace external_browser_test

#endif
