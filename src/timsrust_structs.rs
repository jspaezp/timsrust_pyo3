use pyo3::exceptions::PyIOError;
use pyo3::types::PyString;
use std::path::PathBuf;

use crate::timsrust_converters::{
    converters_for, no_panic, MzConv, PyFrame2RtConverter, PyScan2ImConverter, PyTof2MzConverter,
};
use crate::timsrust_enums::{PyAcquisitionType, PyMSLevel};
use pyo3::prelude::*;
use std::fmt::Display;
use timsrust::core::{Frame, Mz, Precursor, QuadrupoleSettings, Spectrum, TofIndex};
use timsrust::tdf::{Metadata, TdfFrameReader};

#[derive(Clone, Debug, PartialEq)]
#[pyclass(name = "QuadrupoleSettings")]
pub struct PyQuadrupoleSettings {
    #[pyo3(get)]
    pub index: usize,
    #[pyo3(get)]
    pub scan_starts: Vec<usize>,
    #[pyo3(get)]
    pub scan_ends: Vec<usize>,
    #[pyo3(get)]
    pub isolation_mz: Vec<f64>,
    #[pyo3(get)]
    pub isolation_width: Vec<f64>,
    #[pyo3(get)]
    pub collision_energy: Vec<f64>,
}

impl Display for PyQuadrupoleSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "QuadrupoleSettings(index={}, scan_starts={}, scan_ends={}, isolation_mz={}, isolation_width={}, collision_energy={})",
            self.index,
            format_slice(&self.scan_starts),
            format_slice(&self.scan_ends),
            format_slice(&self.isolation_mz),
            format_slice(&self.isolation_width),
            format_slice(&self.collision_energy),
        )
    }
}

#[pymethods]
impl PyQuadrupoleSettings {
    pub fn __repr__(slf: &Bound<'_, Self>) -> PyResult<String> {
        let class_name: Bound<'_, PyString> = slf.get_type().qualname()?;
        Ok(format!(
            "{}(index={}, scan_starts={}, scan_ends={}, isolation_mz={}, isolation_width={}, collision_energy={})",
            class_name,
            slf.borrow().index,
            format_slice(&slf.borrow().scan_starts),
            format_slice(&slf.borrow().scan_ends),
            format_slice(&slf.borrow().isolation_mz),
            format_slice(&slf.borrow().isolation_width),
            format_slice(&slf.borrow().collision_energy),
        ))
    }
}

impl From<&QuadrupoleSettings> for PyQuadrupoleSettings {
    fn from(x: &QuadrupoleSettings) -> Self {
        let windows = &x.isolation_windows;
        PyQuadrupoleSettings {
            index: x.index,
            scan_starts: x.scan_starts.to_owned(),
            scan_ends: x.scan_ends.to_owned(),
            isolation_mz: windows.iter().map(|w| f64::from(w.center())).collect(),
            isolation_width: windows.iter().map(|w| f64::from(w.width())).collect(),
            collision_energy: windows.iter().map(|w| w.collision_energy()).collect(),
        }
    }
}

#[pyclass(name = "Frame")]
pub struct PyFrame {
    #[pyo3(get)]
    pub scan_offsets: Vec<usize>,
    #[pyo3(get)]
    pub tof_indices: Vec<u32>,
    #[pyo3(get)]
    pub intensities: Vec<u32>,
    #[pyo3(get)]
    pub index: usize,
    #[pyo3(get)]
    pub rt: f64,
    #[pyo3(get)]
    pub acquisition_type: PyAcquisitionType,
    #[pyo3(get)]
    pub ms_level: PyMSLevel,
    #[pyo3(get)]
    pub quadrupole_settings: PyQuadrupoleSettings,
    #[pyo3(get)]
    pub intensity_correction_factor: f64,
}

impl From<&Frame> for PyFrame {
    fn from(frame: &Frame) -> Self {
        let info = frame.info();
        let ions = frame.ions();
        PyFrame {
            scan_offsets: ions.scan_offsets().to_owned(),
            tof_indices: ions.tof_indices().iter().map(|x| u32::from(*x)).collect(),
            intensities: ions.intensities().iter().map(|x| u32::from(*x)).collect(),
            index: info.index(),
            rt: info.rt_in_seconds(),
            acquisition_type: PyAcquisitionType::from(&info.acquisition_type()),
            ms_level: PyMSLevel::from(&info.ms_level()),
            quadrupole_settings: PyQuadrupoleSettings::from(info.quadrupole_settings().as_ref()),
            intensity_correction_factor: info.intensity_correction_factor(),
        }
    }
}

#[pymethods]
impl PyFrame {
    pub fn __repr__(&self) -> String {
        let start_section = format!(
            "index={}, rt={}, acquisition_type={}, ms_level={}, quadrupole_settings={}, intensity_correction_factor={}",
            self.index,
            self.rt,
            self.acquisition_type,
            self.ms_level,
            self.quadrupole_settings,
            self.intensity_correction_factor,
        );
        let arr_section = format!(
            "\n scan_offsets={},\n tof_indices={},\n intensities={}",
            format_slice(&self.scan_offsets),
            format_slice(&self.tof_indices),
            format_slice(&self.intensities),
        );
        format!("Frame({arr_section},\n {start_section})")
    }

    fn get_corrected_intensities(&self) -> Vec<f64> {
        self.intensities
            .iter()
            .map(|x| *x as f64 * self.intensity_correction_factor)
            .collect()
    }
}

#[pyclass(name = "Spectrum")]
pub struct PySpectrum {
    #[pyo3(get)]
    pub mz_values: Vec<f64>,
    #[pyo3(get)]
    pub intensities: Vec<f64>,
    #[pyo3(get)]
    pub precursor: Option<PyPrecursor>,
    #[pyo3(get)]
    pub index: usize,
    #[pyo3(get)]
    pub collision_energy: f64,
    #[pyo3(get)]
    pub isolation_mz: f64,
    #[pyo3(get)]
    pub isolation_width: f64,
}

impl From<Spectrum<Mz>> for PySpectrum {
    fn from(spectrum: Spectrum<Mz>) -> Self {
        let window = spectrum.isolation_window();
        PySpectrum {
            mz_values: spectrum.mz_values().iter().map(|x| f64::from(*x)).collect(),
            intensities: spectrum.intensities().to_owned(),
            precursor: spectrum.precursor().as_ref().map(PyPrecursor::new),
            index: spectrum.index(),
            collision_energy: window.collision_energy(),
            isolation_mz: f64::from(window.center()),
            isolation_width: f64::from(window.width()),
        }
    }
}

impl PySpectrum {
    /// Convert a raw TDF spectrum, which is numbered by its position in
    /// the reader.
    pub fn from_tof(spectrum: Spectrum<TofIndex>, converter: &MzConv, index: usize) -> Self {
        let mut spectrum = PySpectrum::from(spectrum.convert_to(converter));
        spectrum.index = index;
        spectrum
    }
}

#[pymethods]
impl PySpectrum {
    pub fn __repr__(slf: &Bound<'_, Self>) -> PyResult<String> {
        let class_name: Bound<'_, PyString> = slf.get_type().qualname()?;
        Ok(format!(
            "{}(\n index={},\n mz_values={},\n intensities={},\n precursor={},\n collision_energy={}, isolation_mz={}, isolation_width={})",
            class_name,
            slf.borrow().index,
            format_slice(&slf.borrow().mz_values),
            format_slice(&slf.borrow().intensities),
            match &slf.borrow().precursor {
                Some(x) => format!("{}", x),
                None => "None".to_string(),
            },
            slf.borrow().collision_energy,
            slf.borrow().isolation_mz,
            slf.borrow().isolation_width,
        ))
    }
}

#[pyclass(name = "Metadata")]
pub struct PyMetadata {
    #[pyo3(get)]
    pub path: PathBuf,
    #[pyo3(get)]
    pub rt_converter: PyFrame2RtConverter,
    #[pyo3(get)]
    pub im_converter: PyScan2ImConverter,
    #[pyo3(get)]
    pub mz_converter: PyTof2MzConverter,
    #[pyo3(get)]
    pub compression_type: u8,
    #[pyo3(get)]
    pub lower_rt: f64,
    #[pyo3(get)]
    pub upper_rt: f64,
    #[pyo3(get)]
    pub lower_im: f64,
    #[pyo3(get)]
    pub upper_im: f64,
    #[pyo3(get)]
    pub lower_mz: f64,
    #[pyo3(get)]
    pub upper_mz: f64,
}

#[pymethods]
impl PyMetadata {
    #[new]
    #[pyo3(signature = (path, calibrated=true))]
    pub fn new(py: Python<'_>, path: PathBuf, calibrated: bool) -> PyResult<Self> {
        let path_str = path
            .to_str()
            .ok_or_else(|| PyIOError::new_err("The path is not valid UTF-8"))?;
        let open_error =
            |e: String| PyIOError::new_err(format!("Could not open '{path_str}': {e}"));
        let (metadata, rt_values) = no_panic(path_str, || {
            let metadata = Metadata::new(path_str).map_err(|e| open_error(e.to_string()))?;
            let reader = TdfFrameReader::new(path_str).map_err(|e| open_error(e.to_string()))?;
            let mut ids: Vec<usize> = reader.iter_indices().collect();
            ids.sort_unstable();
            let rt_values = ids
                .iter()
                .map(|id| reader.get_info(*id).map(|info| info.rt_in_seconds()))
                .collect::<Result<Vec<f64>, _>>()
                .map_err(|e| open_error(e.to_string()))?;
            Ok((metadata, rt_values))
        })?;
        let converters = converters_for(py, path_str, calibrated)?;
        Ok(PyMetadata {
            path: path.clone(),
            rt_converter: PyFrame2RtConverter { rt_values },
            im_converter: PyScan2ImConverter {
                converter: converters.im,
            },
            mz_converter: PyTof2MzConverter {
                converter: converters.mz,
            },
            compression_type: metadata.compression_type(),
            lower_rt: f64::from(metadata.lower_rt()),
            upper_rt: f64::from(metadata.upper_rt()),
            lower_im: f64::from(metadata.lower_im()),
            upper_im: f64::from(metadata.upper_im()),
            lower_mz: f64::from(metadata.lower_mz()),
            upper_mz: f64::from(metadata.upper_mz()),
        })
    }

    pub fn __repr__(&self) -> String {
        format!("Metadata(path='{}')", self.path.to_str().unwrap_or("None"))
    }

    fn resolve_mzs(&self, tofs: Vec<u32>) -> PyResult<Vec<f64>> {
        tofs.iter().map(|x| self.mz_converter.convert(*x)).collect()
    }

    fn invert_mzs(&self, mzs: Vec<f64>) -> PyResult<Vec<u32>> {
        mzs.iter().map(|x| self.mz_converter.invert(*x)).collect()
    }

    fn resolve_scans(&self, ims: Vec<u32>) -> PyResult<Vec<f64>> {
        ims.iter().map(|x| self.im_converter.convert(*x)).collect()
    }

    fn invert_scans(&self, ims: Vec<f64>) -> PyResult<Vec<u32>> {
        ims.iter().map(|x| self.im_converter.invert(*x)).collect()
    }

    fn resolve_frames(&self, rts: Vec<u32>) -> PyResult<Vec<f64>> {
        rts.iter().map(|x| self.rt_converter.convert(*x)).collect()
    }

    fn invert_frames(&self, rts: Vec<f64>) -> PyResult<Vec<u32>> {
        rts.iter().map(|x| self.rt_converter.invert(*x)).collect()
    }
}

#[derive(Clone)]
#[pyclass(name = "Precursor")]
pub struct PyPrecursor {
    #[pyo3(get)]
    pub mz: f64,
    #[pyo3(get)]
    pub rt: f64,
    #[pyo3(get)]
    pub im: f64,
    #[pyo3(get)]
    pub charge: Option<usize>,
    #[pyo3(get)]
    pub intensity: Option<f64>,
    #[pyo3(get)]
    pub index: usize,
    #[pyo3(get)]
    pub frame_index: usize,
}

impl PyPrecursor {
    fn new(precursor: &Precursor) -> Self {
        PyPrecursor {
            mz: f64::from(precursor.mz()),
            rt: f64::from(precursor.rt()),
            im: f64::from(precursor.im()),
            charge: precursor.charge().as_ref().map(|x| i8::from(*x) as usize),
            intensity: *precursor.intensity(),
            index: precursor.index(),
            frame_index: usize::from(precursor.frame_index()),
        }
    }
}

impl Display for PyPrecursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Precursor(mz={}, rt={}, im={}, charge={}, intensity={})",
            self.mz,
            self.rt,
            self.im,
            match self.charge {
                Some(x) => format!("{}", x),
                None => "None".to_string(),
            },
            match self.intensity {
                Some(x) => format!("{}", x),
                None => "None".to_string(),
            }
        )
    }
}

#[pymethods]
impl PyPrecursor {
    pub fn __repr__(slf: &Bound<'_, Self>) -> PyResult<String> {
        let class_name: Bound<'_, PyString> = slf.get_type().qualname()?;
        Ok(format!(
            "{}(mz={}, rt={}, im={}, charge={}, intensity={})",
            class_name,
            slf.borrow().mz,
            slf.borrow().rt,
            slf.borrow().im,
            match slf.borrow().charge {
                Some(x) => format!("{}", x),
                None => "None".to_string(),
            },
            match slf.borrow().intensity {
                Some(x) => format!("{}", x),
                None => "None".to_string(),
            },
        ))
    }
}

fn format_slice<T>(slc: &[T]) -> String
where
    T: Display,
{
    if slc.len() <= 10 {
        format!(
            "[{}]",
            slc.iter()
                .map(|x| format!("{}", x))
                .collect::<Vec<String>>()
                .join(", ")
        )
    } else {
        format!(
            "[{}...len={}]",
            slc[..10]
                .iter()
                .map(|x| format!("{}", x))
                .collect::<Vec<String>>()
                .join(", "),
            slc.len()
        )
    }
}
