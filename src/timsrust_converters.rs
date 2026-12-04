use std::ffi::CString;
use std::panic::{catch_unwind, AssertUnwindSafe};

use pyo3::exceptions::{PyIOError, PyUserWarning, PyValueError};
use pyo3::prelude::*;
use timsrust::core::{Converter, Im, Mz, ScanIndex, TofIndex};
use timsrust::tdf::TDFPath;
use timsrust::{ImConverter, MzConverter};
use timsrust_calibration::{CalibratedScan2ImConverter, CalibratedTof2MzConverter, RunCalibration};

/// Run a closure, turning a Rust panic into a Python `IOError`.
///
/// Several timsrust constructors unwrap internally, so a malformed file
/// would otherwise surface in Python as a `PanicException`.
pub fn no_panic<T>(what: &str, f: impl FnOnce() -> PyResult<T>) -> PyResult<T> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(x) => x,
        Err(_) => Err(PyIOError::new_err(format!(
            "{what}: the file could not be read by timsrust"
        ))),
    }
}

/// A TOF index -> m/z converter, either timsrust's own or a calibrated one.
#[derive(Clone, Debug)]
pub enum MzConv {
    Stock(MzConverter),
    Calibrated(CalibratedTof2MzConverter),
}

impl Converter<TofIndex, Mz> for MzConv {
    fn convert(&self, value: TofIndex) -> Mz {
        match self {
            MzConv::Stock(c) => c.convert(value),
            MzConv::Calibrated(c) => c.convert(value),
        }
    }
}

impl Converter<Mz, TofIndex> for MzConv {
    fn convert(&self, value: Mz) -> TofIndex {
        match self {
            MzConv::Stock(c) => c.convert(value),
            MzConv::Calibrated(c) => c.convert(value),
        }
    }
}

/// A scan index -> ion mobility converter, either timsrust's own or a
/// calibrated one.
#[derive(Clone, Debug)]
pub enum ImConv {
    Stock(ImConverter),
    Calibrated(CalibratedScan2ImConverter),
}

impl Converter<ScanIndex, Im> for ImConv {
    fn convert(&self, value: ScanIndex) -> Im {
        match self {
            ImConv::Stock(c) => c.convert(value),
            ImConv::Calibrated(c) => c.convert(value),
        }
    }
}

impl Converter<Im, ScanIndex> for ImConv {
    fn convert(&self, value: Im) -> ScanIndex {
        match self {
            ImConv::Stock(c) => c.convert(value),
            ImConv::Calibrated(c) => c.convert(value),
        }
    }
}

/// The converters to use for one run.
pub struct RunConverters {
    pub mz: MzConv,
    pub im: ImConv,
    /// Whether the run is a TDF (`analysis.tdf`) acquisition.
    pub is_tdf: bool,
}

fn warn(py: Python<'_>, message: String) -> PyResult<()> {
    let message = CString::new(message).map_err(|e| PyValueError::new_err(e.to_string()))?;
    PyErr::warn(py, &py.get_type::<PyUserWarning>(), &message, 1)
}

/// Build the m/z and ion mobility converters for a run.
///
/// With `calibrated`, TDF runs use the calibration that the instrument
/// stored in `analysis.tdf` (through `timsrust-calibration`). The m/z and
/// ion mobility converters fall back to timsrust's own, independently and
/// with a warning, when the file lacks what the calibration needs. Other
/// formats always use timsrust's converters, because their peaks are not
/// stored as TOF indices.
pub fn converters_for(py: Python<'_>, path: &str, calibrated: bool) -> PyResult<RunConverters> {
    let is_tdf = TDFPath::new(path).is_ok();
    let (stock_mz, stock_im) = no_panic(path, || {
        let not_found = || PyIOError::new_err(format!("Could not open '{path}' as timsTOF data"));
        Ok((
            MzConverter::new(path).ok_or_else(not_found)?,
            ImConverter::new(path).ok_or_else(not_found)?,
        ))
    })?;
    let mut converters = RunConverters {
        mz: MzConv::Stock(stock_mz),
        im: ImConv::Stock(stock_im),
        is_tdf,
    };
    if !(calibrated && is_tdf) {
        return Ok(converters);
    }

    let calibration = match RunCalibration::from_path(path) {
        Ok(x) => x,
        Err(e) => {
            warn(
                py,
                format!(
                    "No usable calibration in '{path}' ({e}). \
                     Using uncalibrated m/z and ion mobility values."
                ),
            )?;
            return Ok(converters);
        }
    };
    match calibration.mz_converter_median() {
        Ok(x) => converters.mz = MzConv::Calibrated(x),
        Err(e) => warn(
            py,
            format!(
                "No usable m/z calibration in '{path}' ({e}). \
                 Using uncalibrated m/z values."
            ),
        )?,
    }
    match calibration.im_converter_median() {
        Ok(x) => converters.im = ImConv::Calibrated(x),
        Err(e) => warn(
            py,
            format!(
                "No usable ion mobility calibration in '{path}' ({e}). \
                 Using uncalibrated ion mobility values."
            ),
        )?,
    }
    Ok(converters)
}

#[pyclass(name = "Tof2MzConverter")]
#[derive(Clone)]
pub struct PyTof2MzConverter {
    pub converter: MzConv,
}

impl PyTof2MzConverter {
    pub fn convert(&self, tof: u32) -> PyResult<f64> {
        let tof = TofIndex::try_from(tof)
            .map_err(|_| PyValueError::new_err(format!("Invalid TOF index: {tof}")))?;
        Ok(f64::from(self.converter.convert(tof)))
    }

    pub fn invert(&self, mz: f64) -> PyResult<u32> {
        if !mz.is_finite() || mz < 0.0 {
            return Err(PyValueError::new_err(format!("Invalid m/z: {mz}")));
        }
        let tof: TofIndex = self.converter.convert(Mz::from(mz));
        Ok(u32::from(tof))
    }
}

#[pyclass(name = "Scan2ImConverter")]
#[derive(Clone)]
pub struct PyScan2ImConverter {
    pub converter: ImConv,
}

impl PyScan2ImConverter {
    pub fn convert(&self, scan: u32) -> PyResult<f64> {
        let scan = ScanIndex::try_from(scan)
            .map_err(|_| PyValueError::new_err(format!("Invalid scan index: {scan}")))?;
        Ok(f64::from(self.converter.convert(scan)))
    }

    pub fn invert(&self, im: f64) -> PyResult<u32> {
        if !im.is_finite() {
            return Err(PyValueError::new_err(format!("Invalid ion mobility: {im}")));
        }
        let scan: ScanIndex = self.converter.convert(Im::from(im));
        Ok(u32::from(scan))
    }
}

/// A converter between positions in the run's frames and retention times.
///
/// Positions are 0-based offsets into the frames sorted by their index,
/// which is how earlier versions of these bindings behaved.
#[pyclass(name = "Frame2RtConverter")]
#[derive(Clone)]
pub struct PyFrame2RtConverter {
    pub rt_values: Vec<f64>,
}

impl PyFrame2RtConverter {
    pub fn convert(&self, frame: u32) -> PyResult<f64> {
        self.rt_values.get(frame as usize).copied().ok_or_else(|| {
            PyValueError::new_err(format!(
                "Frame {frame} is out of range for a run with {} frames",
                self.rt_values.len()
            ))
        })
    }

    pub fn invert(&self, rt: f64) -> PyResult<u32> {
        if rt.is_nan() {
            return Err(PyValueError::new_err("Invalid retention time: NaN"));
        }
        let index = self.rt_values.partition_point(|x| *x < rt);
        Ok(index as u32)
    }
}
