import warnings

import pytest
import timsrust_pyo3

DIA = "230711_idleflow_400-1000mz_25mz_diaPasef_10sec.d"
DDA = "dda_test.d"


def test_spectra_are_calibrated_by_default(shared_datadir):
    file = str(shared_datadir / DIA)
    default = timsrust_pyo3.read_all_spectra(file)
    calibrated = timsrust_pyo3.read_all_spectra(file, calibrated=True)
    stock = timsrust_pyo3.read_all_spectra(file, calibrated=False)

    assert len(default) == len(calibrated) == len(stock) == 348
    assert default[0].mz_values == calibrated[0].mz_values
    assert stock[0].mz_values[0] == 116.25158757494638
    assert calibrated[0].mz_values[0] == pytest.approx(116.25118400017539)

    n_different = 0
    for cal, raw in zip(calibrated, stock, strict=True):
        # Calibration moves the peaks, but only slightly, and changes
        # nothing else about them.
        assert cal.index == raw.index
        assert cal.intensities == raw.intensities
        assert cal.mz_values == pytest.approx(raw.mz_values, rel=2e-5)
        n_different += cal.mz_values != raw.mz_values

        # The precursor m/z is stored by the instrument, not calibrated.
        assert cal.precursor.mz == raw.precursor.mz
        assert cal.isolation_mz == raw.isolation_mz

    assert n_different == len(stock)


def test_precursor_mobility_is_calibrated(shared_datadir):
    file = str(shared_datadir / DIA)
    calibrated = timsrust_pyo3.SpectrumReader(file).get(0)
    stock = timsrust_pyo3.SpectrumReader(file, calibrated=False).get(0)

    assert stock.precursor.im == pytest.approx(1.161723163841808)
    assert calibrated.precursor.im == pytest.approx(1.191299815560482)


def test_metadata_calibration(shared_datadir):
    file = str(shared_datadir / DIA / "analysis.tdf")
    calibrated = timsrust_pyo3.Metadata(file)
    stock = timsrust_pyo3.Metadata(file, calibrated=False)

    tofs = [7269, 226179]
    assert stock.resolve_mzs(tofs) == [111.70270406113804, 767.4671439486657]
    assert calibrated.resolve_mzs(tofs) == pytest.approx(
        [111.70228399327773, 767.471200747152]
    )

    # The acquisition ranges are read from the file either way.
    assert calibrated.lower_mz == stock.lower_mz == 100.0
    assert calibrated.upper_im == stock.upper_im == 1.37


@pytest.mark.parametrize("calibrated", [True, False])
def test_converters_round_trip(shared_datadir, calibrated):
    file = str(shared_datadir / DIA / "analysis.tdf")
    metadata = timsrust_pyo3.Metadata(file, calibrated=calibrated)

    tofs = [7269, 226179, 400000]
    assert metadata.invert_mzs(metadata.resolve_mzs(tofs)) == tofs

    scans = [0, 5, 400, 709]
    assert metadata.invert_scans(metadata.resolve_scans(scans)) == scans

    frames = [0, 1, 130]
    rts = metadata.resolve_frames(frames)
    assert rts[0] == metadata.lower_rt
    assert rts[-1] == metadata.upper_rt
    assert metadata.invert_frames(rts) == frames


def test_missing_calibration_warns(shared_datadir):
    file = str(shared_datadir / DDA)
    with pytest.warns(UserWarning, match="No usable calibration"):
        fallback = timsrust_pyo3.read_all_spectra(file)

    with warnings.catch_warnings():
        warnings.simplefilter("error")
        stock = timsrust_pyo3.read_all_spectra(file, calibrated=False)

    assert len(fallback) == len(stock) == 3
    for spec, expected in zip(fallback, stock, strict=True):
        assert spec.mz_values == expected.mz_values
        assert spec.precursor.im == expected.precursor.im

    with pytest.warns(UserWarning, match="No usable calibration"):
        timsrust_pyo3.SpectrumReader(file)

    with pytest.warns(UserWarning, match="No usable calibration"):
        timsrust_pyo3.Metadata(str(shared_datadir / DDA / "analysis.tdf"))


@pytest.mark.parametrize("file", [DIA, DDA])
def test_spectrum_reader_get(shared_datadir, file):
    reader = timsrust_pyo3.SpectrumReader(str(shared_datadir / file), calibrated=False)
    spectra = list(reader)
    assert len(spectra) == len(reader) > 0

    for index in (0, len(reader) - 1):
        spectrum = reader.get(index)
        assert spectrum.index == index
        assert spectrum.mz_values == spectra[index].mz_values
        assert spectrum.intensities == spectra[index].intensities

    with pytest.raises(IndexError, match="out of range"):
        reader.get(len(reader))


def test_new_with_span_step(shared_datadir):
    file = str(shared_datadir / DIA)
    reader = timsrust_pyo3.SpectrumReader.new_with_span_step(file, 0.05, 0.02)
    stock = timsrust_pyo3.SpectrumReader.new_with_span_step(
        file, 0.05, 0.02, calibrated=False
    )

    # Splitting the quadrupole windows by mobility yields more spectra.
    assert len(reader) > len(timsrust_pyo3.SpectrumReader(file))
    assert len(stock) > len(timsrust_pyo3.SpectrumReader(file))
    assert len(reader.get(0).mz_values) > 0


@pytest.mark.parametrize("file", [DIA, DDA])
def test_frame_order(shared_datadir, file):
    reader = timsrust_pyo3.FrameReader(str(shared_datadir / file))
    frames = reader.read_all_frames()

    assert len(frames) == len(reader) > 1
    assert [f.index for f in frames] == list(range(1, len(frames) + 1))
    assert [f.index for f in reader] == [f.index for f in frames]

    for position in (0, len(frames) - 1):
        frame = reader.read_frame(position)
        assert frame.index == frames[position].index
        assert frame.tof_indices == frames[position].tof_indices
        assert frame.intensities == frames[position].intensities
        assert frame.scan_offsets == frames[position].scan_offsets

    with pytest.raises(IndexError, match="out of range"):
        reader.read_frame(len(frames))


def test_missing_files_raise(tmp_path):
    missing = str(tmp_path / "missing.d")
    with pytest.raises(OSError, match="Could not open"):
        timsrust_pyo3.read_all_spectra(missing)

    with pytest.raises(OSError, match="Could not open"):
        timsrust_pyo3.read_all_frames(missing)

    with pytest.raises(OSError, match="Could not open"):
        timsrust_pyo3.SpectrumReader(missing)

    with pytest.raises(OSError, match="Could not open"):
        timsrust_pyo3.FrameReader(missing)

    with pytest.raises(OSError, match="Could not open"):
        timsrust_pyo3.Metadata(missing + "/analysis.tdf")


def test_invalid_conversions_raise(shared_datadir):
    file = str(shared_datadir / DIA / "analysis.tdf")
    metadata = timsrust_pyo3.Metadata(file)

    with pytest.raises(ValueError, match="out of range"):
        metadata.resolve_frames([131])

    with pytest.raises(ValueError, match="Invalid m/z"):
        metadata.invert_mzs([float("nan")])

    with pytest.raises(ValueError, match="Invalid ion mobility"):
        metadata.invert_scans([float("inf")])
