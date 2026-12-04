use std::sync::Arc;

use pyo3::exceptions::{PyIOError, PyIndexError};
use pyo3::prelude::*;
use rayon::iter::{IntoParallelIterator, IntoParallelRefIterator, ParallelIterator};
use timsrust::core::utils::reader::Reader;
use timsrust::core::{AcquisitionType, MSLevel};
use timsrust::tdf::{
    FrameWindowSplittingConfiguration, QuadWindowExpansionStrategy, SpectrumProcessingParams,
    SpectrumReaderConfig, TDFSpectrumReader, TdfFrameReader,
};
use timsrust::{ImConverter, SpectrumReader, TimsTofPath};

use crate::timsrust_converters::{converters_for, no_panic, ImConv, MzConv};
use crate::timsrust_structs::{PyFrame, PySpectrum};

/// The message timsrust uses for a frame without any peaks.
const EMPTY_FRAME: &str = "No binary data";

#[pyclass(name = "FrameReader")]
pub struct PyFrameReader {
    pub reader: TdfFrameReader,
    /// The frame indices (the `Id` column of the `Frames` table), sorted.
    ids: Vec<usize>,
    i: usize, // Using here so I can implement __iter__  and __next__
}

impl PyFrameReader {
    /// Read the frame with the given index in the `Frames` table.
    fn read_id(&self, id: usize) -> PyResult<PyFrame> {
        let frame = match self.reader.get_frame(id) {
            Ok(x) => x,
            // A frame without peaks is not an error for our purposes.
            Err(e) if e.to_string() == EMPTY_FRAME => self
                .reader
                .get_partial_frame_without_ions(id)
                .map_err(|e| frame_error(id, e))?,
            Err(e) => return Err(frame_error(id, e)),
        };
        Ok(PyFrame::from(&frame))
    }

    /// Read every frame whose metadata passes the filter, in index order.
    fn read_where(
        &self,
        keep: impl Fn(AcquisitionType, MSLevel) -> bool + Sync,
    ) -> PyResult<Vec<PyFrame>> {
        let mut ids = Vec::with_capacity(self.ids.len());
        for id in &self.ids {
            let info = self.reader.get_info(*id).map_err(|e| frame_error(*id, e))?;
            if keep(info.acquisition_type(), info.ms_level()) {
                ids.push(*id);
            }
        }
        ids.par_iter().map(|id| self.read_id(*id)).collect()
    }
}

fn frame_error(id: usize, e: impl std::fmt::Display) -> PyErr {
    PyIOError::new_err(format!("Could not read frame {id}: {e}"))
}

#[pymethods]
impl PyFrameReader {
    #[new]
    pub fn new(path: &str) -> PyResult<Self> {
        let reader = no_panic(path, || {
            TdfFrameReader::new(path)
                .map_err(|e| PyIOError::new_err(format!("Could not open '{path}': {e}")))
        })?;
        let mut ids: Vec<usize> = reader.iter_indices().collect();
        ids.sort_unstable();
        Ok(PyFrameReader { reader, ids, i: 0 })
    }

    pub fn read_frame(&self, index: usize) -> PyResult<PyFrame> {
        match self.ids.get(index) {
            Some(id) => self.read_id(*id),
            None => Err(PyIndexError::new_err(format!(
                "Frame {index} is out of range for a run with {} frames",
                self.ids.len()
            ))),
        }
    }

    pub fn read_all_frames(&self) -> PyResult<Vec<PyFrame>> {
        self.ids.par_iter().map(|id| self.read_id(*id)).collect()
    }

    pub fn read_dia_frames(&self) -> PyResult<Vec<PyFrame>> {
        self.read_where(|acquisition, ms_level| {
            (acquisition == AcquisitionType::DIAPASEF) && (ms_level == MSLevel::MS2)
        })
    }

    pub fn read_ms1_frames(&self) -> PyResult<Vec<PyFrame>> {
        self.read_where(|_, ms_level| ms_level == MSLevel::MS1)
    }

    pub fn __len__(&self) -> usize {
        self.ids.len()
    }

    pub fn __iter__(mut slf: PyRefMut<'_, Self>) -> PyRefMut<'_, Self> {
        slf.i = 0;
        slf
    }

    pub fn __next__(mut slf: PyRefMut<'_, Self>) -> PyResult<Option<PyFrame>> {
        if slf.i < slf.ids.len() {
            let frame = slf.read_id(slf.ids[slf.i]);
            slf.i += 1;
            frame.map(Some)
        } else {
            Ok(None)
        }
    }
}

/// The reader behind a `SpectrumReader`.
///
/// TDF runs are read as raw TOF spectra so that the m/z conversion can be
/// chosen here. Every other format goes through timsrust's own reader.
enum Inner {
    Tdf {
        reader: TDFSpectrumReader<ImConv>,
        mz: MzConv,
    },
    Other(SpectrumReader),
}

impl Inner {
    fn open(
        py: Python<'_>,
        path: &str,
        calibrated: bool,
        mobility_span_step: Option<(f64, f64)>,
    ) -> PyResult<Self> {
        let open_error = |e: String| PyIOError::new_err(format!("Could not open '{path}': {e}"));
        TimsTofPath::new(path).map_err(|e| open_error(e.to_string()))?;
        let converters = converters_for(py, path, calibrated)?;
        if converters.is_tdf {
            let im = Arc::new(converters.im);
            let mut config = SpectrumReaderConfig::<ImConv>::default();
            if let Some(span_step) = mobility_span_step {
                config.frame_splitting_params = FrameWindowSplittingConfiguration::Quadrupole(
                    QuadWindowExpansionStrategy::UniformMobility(span_step, Some(im.clone())),
                );
            }
            let reader = no_panic(path, || {
                TDFSpectrumReader::new(path, config, im).map_err(|e| open_error(e.to_string()))
            })?;
            return Ok(Inner::Tdf {
                reader,
                mz: converters.mz,
            });
        }

        let mut builder = SpectrumReader::build();
        if let Some(span_step) = mobility_span_step {
            builder = builder.with_config(SpectrumReaderConfig::<ImConverter> {
                frame_splitting_params: FrameWindowSplittingConfiguration::Quadrupole(
                    QuadWindowExpansionStrategy::UniformMobility(span_step, None),
                ),
                spectrum_processing_params: SpectrumProcessingParams::default(),
            });
        }
        let reader = no_panic(path, || {
            builder
                .with_path(path)
                .finalize()
                .map_err(|e| open_error(e.to_string()))
        })?;
        Ok(Inner::Other(reader))
    }

    fn len(&self) -> usize {
        match self {
            Inner::Tdf { reader, .. } => reader.len(),
            Inner::Other(reader) => reader.len(),
        }
    }

    fn get(&self, index: usize) -> PyResult<PySpectrum> {
        if index >= self.len() {
            return Err(PyIndexError::new_err(format!(
                "Spectrum {index} is out of range for a run with {} spectra",
                self.len()
            )));
        }
        let error = |e: String| PyIOError::new_err(format!("Could not read spectrum {index}: {e}"));
        match self {
            Inner::Tdf { reader, mz } => {
                let spectrum = reader.get(index).map_err(|e| error(e.to_string()))?;
                Ok(PySpectrum::from_tof(spectrum, mz, index))
            }
            Inner::Other(reader) => {
                let spectrum = reader.get(index).map_err(|e| error(e.to_string()))?;
                Ok(PySpectrum::from(spectrum))
            }
        }
    }

    fn get_all(&self) -> PyResult<Vec<PySpectrum>> {
        (0..self.len())
            .into_par_iter()
            .map(|index| self.get(index))
            .collect()
    }
}

#[pyclass(name = "SpectrumReader")]
pub struct PySpectrumReader {
    reader: Inner,
    i: usize, // Using here so I can implement __iter__  and __next__
}

impl PySpectrumReader {
    pub fn read_all_spectra(&self) -> PyResult<Vec<PySpectrum>> {
        self.reader.get_all()
    }
}

#[pymethods]
impl PySpectrumReader {
    #[new]
    #[pyo3(signature = (path, calibrated=true))]
    pub fn new(py: Python<'_>, path: &str, calibrated: bool) -> PyResult<Self> {
        Ok(PySpectrumReader {
            reader: Inner::open(py, path, calibrated, None)?,
            i: 0,
        })
    }

    #[staticmethod]
    #[pyo3(signature = (path, mobility_span, mobility_step, calibrated=true))]
    fn new_with_span_step(
        py: Python<'_>,
        path: &str,
        mobility_span: f64,
        mobility_step: f64,
        calibrated: bool,
    ) -> PyResult<Self> {
        Ok(PySpectrumReader {
            reader: Inner::open(py, path, calibrated, Some((mobility_span, mobility_step)))?,
            i: 0,
        })
    }

    pub fn __len__(&self) -> usize {
        self.reader.len()
    }

    pub fn get(&self, index: usize) -> PyResult<PySpectrum> {
        self.reader.get(index)
    }

    pub fn __iter__(mut slf: PyRefMut<'_, Self>) -> PyRefMut<'_, Self> {
        slf.i = 0;
        slf
    }

    pub fn __next__(mut slf: PyRefMut<'_, Self>) -> PyResult<Option<PySpectrum>> {
        if slf.i < slf.reader.len() {
            let spectrum = slf.reader.get(slf.i);
            slf.i += 1;
            spectrum.map(Some)
        } else {
            Ok(None)
        }
    }
}
