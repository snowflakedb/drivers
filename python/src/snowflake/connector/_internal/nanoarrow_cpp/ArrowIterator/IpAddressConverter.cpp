#include "IpAddressConverter.hpp"

#ifdef _WIN32
#include <ws2tcpip.h>
#else
#include <arpa/inet.h>
#endif

#include <atomic>
#include <cstring>
#include <memory>

namespace sf {

namespace {

PyObject* bigEndianToPyLong(const unsigned char* bytes, size_t size) {
#if PY_VERSION_HEX >= 0x030D0000
  return PyLong_FromUnsignedNativeBytes(bytes, size, Py_ASNATIVEBYTES_BIG_ENDIAN);
#else
  return _PyLong_FromByteArray(bytes, size, /*little_endian=*/0, /*is_signed=*/0);
#endif
}

}  // namespace

IpAddressConverter::IpAddressConverter(ArrowArrayView* array) : StringConverter(array) {}

const IpAddressConverter::IpAddressTypes* IpAddressConverter::ipAddressTypes() {
  // Importing runs Python code, which can switch threads (and free-threaded builds have no GIL),
  // so racing threads may each build a cache; the first one published is kept. It is never freed,
  // so its references are not released after interpreter shutdown.
  static std::atomic<const IpAddressTypes*> types(nullptr);
  const IpAddressTypes* published = types.load(std::memory_order_acquire);
  if (published != nullptr) {
    return published;
  }
  std::unique_ptr<IpAddressTypes> candidate(new IpAddressTypes());
  py::UniqueRef ipaddressModule(PyImport_ImportModule("ipaddress"));
  if (ipaddressModule.get() == nullptr) {
    return nullptr;
  }
  candidate->ipv4.reset(PyObject_GetAttrString(ipaddressModule.get(), "IPv4Address"));
  candidate->ipv6.reset(PyObject_GetAttrString(ipaddressModule.get(), "IPv6Address"));
  candidate->ipAddress.reset(PyObject_GetAttrString(ipaddressModule.get(), "ip_address"));
  if (candidate->ipv4.get() == nullptr || candidate->ipv6.get() == nullptr || candidate->ipAddress.get() == nullptr) {
    return nullptr;
  }
  if (types.compare_exchange_strong(published, candidate.get(), std::memory_order_acq_rel)) {
    return candidate.release();
  }
  return published;
}

PyObject* IpAddressConverter::toPyObject(int64_t rowIndex) const {
  if (ArrowArrayViewIsNull(m_array, rowIndex)) {
    Py_RETURN_NONE;
  }
  const ArrowStringView view = ArrowArrayViewGetStringUnsafe(m_array, rowIndex);
  const size_t size = static_cast<size_t>(view.size_bytes);
  const IpAddressTypes* types = ipAddressTypes();
  if (types == nullptr) {
    return nullptr;
  }

  // inet_pton needs NUL-terminated text and stops at an embedded NUL, so text with one must not reach it.
  char buffer[INET6_ADDRSTRLEN];
  if (size < sizeof(buffer) && std::memchr(view.data, '\0', size) == nullptr) {
    std::memcpy(buffer, view.data, size);
    buffer[size] = '\0';
    py::UniqueRef value;
    if (std::memchr(buffer, ':', size) != nullptr) {
      unsigned char bytes[16];
      if (inet_pton(AF_INET6, buffer, bytes) == 1) {
        value.reset(bigEndianToPyLong(bytes, sizeof(bytes)));
        return value.get() ? PyObject_CallOneArg(types->ipv6.get(), value.get()) : nullptr;
      }
    } else {
      in_addr address;
      if (inet_pton(AF_INET, buffer, &address) == 1) {
        value.reset(PyLong_FromUnsignedLong(ntohl(address.s_addr)));
        return value.get() ? PyObject_CallOneArg(types->ipv4.get(), value.get()) : nullptr;
      }
    }
  }
  py::UniqueRef text(PyUnicode_FromStringAndSize(view.data, view.size_bytes));
  if (text.get() == nullptr) {
    return nullptr;
  }
  return PyObject_CallOneArg(types->ipAddress.get(), text.get());
}

}  // namespace sf
