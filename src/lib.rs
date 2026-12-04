pub mod timsrust_converters;
pub mod timsrust_enums;
pub mod timsrust_readers;
pub mod timsrust_structs;

use pyo3::prelude::*;

use crate::timsrust_enums::{PyAcquisitionType, PyMSLevel};
use crate::timsrust_readers::{PyFrameReader, PySpectrumReader};
use crate::timsrust_structs::{PyFrame, PyMetadata, PyPrecursor, PyQuadrupoleSettings, PySpectrum};

#[pyfunction]
fn read_all_frames(path: String) -> PyResult<Vec<PyFrame>> {
    PyFrameReader::new(&path)?.read_all_frames()
}

#[pyfunction]
#[pyo3(signature = (path, calibrated=true))]
fn read_all_spectra(py: Python<'_>, path: String, calibrated: bool) -> PyResult<Vec<PySpectrum>> {
    PySpectrumReader::new(py, &path, calibrated)?.read_all_spectra()
}

#[pymodule]
fn timsrust_pyo3(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(read_all_frames, m)?)?;
    m.add_function(wrap_pyfunction!(read_all_spectra, m)?)?;
    m.add_class::<PyFrame>()?;
    m.add_class::<PyFrameReader>()?;
    m.add_class::<PySpectrumReader>()?;
    m.add_class::<PyMetadata>()?;
    m.add_class::<PyPrecursor>()?;
    m.add_class::<PyQuadrupoleSettings>()?;
    m.add_class::<PySpectrum>()?;
    m.add_class::<PyAcquisitionType>()?;
    m.add_class::<PyMSLevel>()?;
    Ok(())
}
