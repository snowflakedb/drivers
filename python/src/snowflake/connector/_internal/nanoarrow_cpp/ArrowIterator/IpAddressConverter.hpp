#ifndef PC_IPADDRESSCONVERTER_HPP
#define PC_IPADDRESSCONVERTER_HPP

#include <memory>

#include "Python/Common.hpp"
#include "StringConverter.hpp"
#include "nanoarrow.h"

namespace sf {

/**
 * Converts canonical IPADDRESS text to ipaddress.IPv4Address / IPv6Address.
 *
 * inet_pton parses the text and the constructors get the address as an int.
 * Text inet_pton rejects is passed to ipaddress.ip_address, which decides
 * whether it is valid.
 */
class IpAddressConverter : public StringConverter {
 public:
  explicit IpAddressConverter(ArrowArrayView* array);

  PyObject* toPyObject(int64_t rowIndex) const override;

 private:
  struct IpAddressTypes {
    py::UniqueRef ipv4;
    py::UniqueRef ipv6;
    py::UniqueRef ipAddress;
  };

  /** Returns the cached ipaddress objects, or nullptr with a Python error set. */
  static const IpAddressTypes* ipAddressTypes();
};

}  // namespace sf

#endif  // PC_IPADDRESSCONVERTER_HPP
