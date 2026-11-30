use std::net::IpAddr;

use arrow::array::{ArrayRef, StringArray};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::PyType;
use sf_types::SnowflakeText;

use super::Column;
use super::decode::{PyMaterializer, TypedColumn};
use crate::arrow::converters::util::downcast_column;
use crate::arrow::plan::SnowflakeFieldType;

pub(super) fn from_column(array: &ArrayRef, field_type: &SnowflakeFieldType) -> PyResult<Column> {
    downcast_column::<StringArray>(array, field_type).map(|array| {
        Column::IpAddress(TypedColumn::new(
            array,
            SnowflakeText,
            IpAddressMaterializer,
        ))
    })
}

pub(crate) struct IpAddressMaterializer;

impl PyMaterializer<SnowflakeText> for IpAddressMaterializer {
    fn materialize<'py>(&self, py: Python<'py>, value: &str) -> PyResult<Bound<'py, PyAny>> {
        // Building from the integer skips Python's text parsing. Text that `std::net` rejects
        // goes to `ipaddress.ip_address`, which raises `ValueError` for invalid input.
        match value.parse::<IpAddr>() {
            Ok(IpAddr::V4(address)) => ipv4_address_type(py)?.call1((u32::from(address),)),
            Ok(IpAddr::V6(address)) => ipv6_address_type(py)?.call1((u128::from(address),)),
            Err(_) => ip_address_factory(py)?.call1((value,)),
        }
    }
}

fn ipv4_address_type(py: Python<'_>) -> PyResult<&Bound<'_, PyType>> {
    static IPV4_ADDRESS: PyOnceLock<Py<PyType>> = PyOnceLock::new();
    IPV4_ADDRESS.import(py, "ipaddress", "IPv4Address")
}

fn ipv6_address_type(py: Python<'_>) -> PyResult<&Bound<'_, PyType>> {
    static IPV6_ADDRESS: PyOnceLock<Py<PyType>> = PyOnceLock::new();
    IPV6_ADDRESS.import(py, "ipaddress", "IPv6Address")
}

fn ip_address_factory(py: Python<'_>) -> PyResult<&Bound<'_, PyAny>> {
    static IP_ADDRESS: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
    IP_ADDRESS.import(py, "ipaddress", "ip_address")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{ArrayRef, Int32Array, StringArray};
    use arrow::datatypes::Schema;
    use pyo3::exceptions::PyValueError;
    use pyo3::prelude::*;

    use crate::arrow::converters::ConversionContext;
    use crate::arrow::converters::test_util::assert_py_none;
    use crate::arrow::plan::SnowflakeFieldType;

    fn assert_py_ip(value: &Bound<'_, PyAny>, class_name: &str, expected: &str) {
        assert_eq!(value.get_type().name().unwrap().to_string(), class_name);
        assert_eq!(value.str().unwrap().to_string(), expected);
    }

    #[test]
    fn ipaddress_converts_to_python_ip_address_with_nulls() {
        Python::initialize();
        let ctx = ConversionContext::new(&Schema::empty()).unwrap();

        let array: ArrayRef = Arc::new(StringArray::from(vec![
            Some("192.168.0.1"),
            None,
            Some("2001:db8::1"),
        ]));
        let column = ctx
            .converter_from_column(&array, &SnowflakeFieldType::IpAddress)
            .unwrap();

        Python::attach(|py| {
            assert_py_ip(&column.to_py(py, 0).unwrap(), "IPv4Address", "192.168.0.1");
            assert_py_none(&column.to_py(py, 1).unwrap());
            assert_py_ip(&column.to_py(py, 2).unwrap(), "IPv6Address", "2001:db8::1");
        });
    }

    #[test]
    fn ipaddress_stays_python_ip_address_with_numpy() {
        Python::initialize();
        let ctx = ConversionContext::with_numpy(&Schema::empty()).unwrap();

        let array: ArrayRef = Arc::new(StringArray::from(vec![Some("10.0.0.1")]));
        let column = ctx
            .converter_from_column(&array, &SnowflakeFieldType::IpAddress)
            .unwrap();

        Python::attach(|py| {
            assert_py_ip(&column.to_py(py, 0).unwrap(), "IPv4Address", "10.0.0.1");
        });
    }

    #[test]
    fn ipaddress_matches_python_ip_address() {
        Python::initialize();
        let ctx = ConversionContext::new(&Schema::empty()).unwrap();

        let inputs = [
            "0.0.0.0",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:10.0.0.1",
            "2001:0db8:0000:0000:0000:0000:0000:0001",
            "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            // `std::net` rejects a zone id, so this takes the `ip_address` fallback.
            "fe80::1%eth0",
        ];
        let array: ArrayRef = Arc::new(StringArray::from(inputs.map(Some).to_vec()));
        let column = ctx
            .converter_from_column(&array, &SnowflakeFieldType::IpAddress)
            .unwrap();

        Python::attach(|py| {
            let ip_address = py
                .import("ipaddress")
                .unwrap()
                .getattr("ip_address")
                .unwrap();
            for (row, input) in inputs.iter().enumerate() {
                let actual = column.to_py(py, row).unwrap();
                let expected = ip_address.call1((*input,)).unwrap();
                assert!(actual.get_type().is(expected.get_type()), "{input}");
                assert!(actual.eq(&expected).unwrap(), "{input}");
                assert_eq!(
                    actual.str().unwrap().to_string(),
                    expected.str().unwrap().to_string(),
                    "{input}"
                );
            }
        });
    }

    #[test]
    fn invalid_ipaddress_text_raises_value_error() {
        Python::initialize();
        let ctx = ConversionContext::new(&Schema::empty()).unwrap();

        let array: ArrayRef = Arc::new(StringArray::from(vec![Some("not-an-ip")]));
        let column = ctx
            .converter_from_column(&array, &SnowflakeFieldType::IpAddress)
            .unwrap();

        Python::attach(|py| {
            let err = column.to_py(py, 0).unwrap_err();
            assert!(err.is_instance_of::<PyValueError>(py), "got {err}");
        });
    }

    #[test]
    fn ipaddress_rejects_non_utf8_array() {
        Python::initialize();
        let ctx = ConversionContext::new(&Schema::empty()).unwrap();

        let array: ArrayRef = Arc::new(Int32Array::from(vec![Some(1)]));
        assert!(
            ctx.converter_from_column(&array, &SnowflakeFieldType::IpAddress)
                .is_err()
        );
    }
}
