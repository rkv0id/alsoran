//! The Python face of the core. Every call returns quietly, whatever happens inside.

use alsoran::{Metric, Options, Run};
use pyo3::prelude::*;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

/// Runs something that must never reach Python as an error.
fn quiet<T: Default>(work: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_default()
}

fn json(text: Option<String>) -> Option<alsoran::Value> {
    serde_json::from_str(&text?).ok()
}

#[pyclass(name = "Run", frozen)]
struct PyRun {
    run: Option<Run>,
}

#[pymethods]
impl PyRun {
    /// `repeat`, `config` and `env` arrive as JSON text.
    #[new]
    #[pyo3(signature = (project, experiment, variant=None, repeat=None, config=None, note=None,
                        title=None, experiment_note=None, data=None, url=None, dir=None,
                        beats=None, silent_after=None, env=None))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        py: Python<'_>,
        project: String,
        experiment: String,
        variant: Option<String>,
        repeat: Option<String>,
        config: Option<String>,
        note: Option<String>,
        title: Option<String>,
        experiment_note: Option<String>,
        data: Option<String>,
        url: Option<String>,
        dir: Option<PathBuf>,
        beats: Option<bool>,
        silent_after: Option<u32>,
        env: Option<String>,
    ) -> Self {
        let options = Options {
            project,
            experiment,
            variant,
            repeat: json(repeat),
            config: json(config),
            note,
            title,
            experiment_note,
            data,
            url,
            dir,
            beats,
            silent_after,
            env: json(env),
        };
        // Starting asks git a question or two: let other Python threads run meanwhile.
        let run = py.detach(|| catch_unwind(AssertUnwindSafe(|| Run::start(options))).ok());
        Self { run }
    }

    #[getter]
    fn id(&self) -> String {
        self.run
            .as_ref()
            .map(|run| run.id().to_string())
            .unwrap_or_default()
    }

    fn log(&self, x: f64, keys: Vec<String>, values: Vec<f64>) {
        quiet(|| {
            if let Some(run) = &self.run {
                let pairs: Vec<(&str, f64)> = keys.iter().map(String::as_str).zip(values).collect();
                run.log(x, &pairs);
            }
        });
    }

    /// `values` arrive as the bytes of 64-bit floats, least significant byte first.
    #[pyo3(signature = (key, values, x=None))]
    fn histogram(&self, py: Python<'_>, key: &str, values: Vec<u8>, x: Option<f64>) {
        py.detach(|| {
            quiet(|| {
                let floats: Vec<f64> = values
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|bytes| f64::from_le_bytes(*bytes))
                    .collect();
                self.run.as_ref().map(|run| run.histogram(key, &floats, x))
            })
        });
    }

    fn number(&self, key: &str, value: f64) {
        quiet(|| self.run.as_ref().map(|run| run.number(key, value)));
    }

    fn note(&self, text: &str) {
        quiet(|| self.run.as_ref().map(|run| run.note(text)));
    }

    #[pyo3(signature = (key, unit=None, x_label=None, summary=None, read_at=None, chart=None))]
    fn metric(
        &self,
        key: &str,
        unit: Option<String>,
        x_label: Option<String>,
        summary: Option<String>,
        read_at: Option<Vec<f64>>,
        chart: Option<String>,
    ) {
        let how = Metric {
            unit,
            x_label,
            summary,
            read_at,
            chart,
        };
        quiet(|| self.run.as_ref().map(|run| run.metric(key, &how)));
    }

    /// Copies a file aside and sends it with the run, in the background.
    #[pyo3(signature = (path, name=None))]
    fn file(&self, py: Python<'_>, path: PathBuf, name: Option<String>) {
        py.detach(|| {
            quiet(|| {
                self.run
                    .as_ref()
                    .map(|run| run.file(&path, name.as_deref()))
            })
        });
    }

    /// Ends the run: finished without a reason, failed with one. Sends for at most 5 s.
    #[pyo3(signature = (reason=None))]
    fn end(&self, py: Python<'_>, reason: Option<String>) {
        py.detach(|| {
            quiet(|| {
                self.run.as_ref().map(|run| match &reason {
                    Some(reason) => run.fail(reason),
                    None => run.finish(),
                })
            })
        });
    }

    /// (lines written, lines the tracker confirmed)
    fn stats(&self) -> (i64, i64) {
        quiet(|| {
            let stats = self.run.as_ref().map(Run::stats);
            stats.map_or((0, 0), |stats| (stats.lines, stats.sent))
        })
    }
}

/// Sends what earlier runs left behind. Returns (files sent, lines sent, files left).
#[pyfunction]
#[pyo3(signature = (url, dir=None))]
fn replay(py: Python<'_>, url: String, dir: Option<PathBuf>) -> (usize, i64, usize) {
    py.detach(|| {
        quiet(|| {
            let done = alsoran::replay(&url, &dir.unwrap_or_else(alsoran::default_dir));
            (done.files, done.lines, done.left)
        })
    })
}

#[pyfunction]
fn default_dir() -> PathBuf {
    alsoran::default_dir()
}

#[pymodule]
fn _core(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<PyRun>()?;
    module.add_function(wrap_pyfunction!(replay, module)?)?;
    module.add_function(wrap_pyfunction!(default_dir, module)?)?;
    Ok(())
}
