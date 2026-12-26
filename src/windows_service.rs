#[cfg(windows)]
pub mod imp {
  use std::{
    ffi::OsString,
    sync::{Arc, OnceLock},
    time::Duration,
  };
  use tokio::sync::oneshot;
  use tracing::error;
  use windows_service::{
    define_windows_service,
    service::{
      ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
      ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
  };

  const SERVICE_NAME: &str = "MyAnalytics";

  type ServiceRunner = fn(oneshot::Receiver<()>, Box<dyn FnOnce() + Send>) -> anyhow::Result<()>;
  static RUNNER: OnceLock<ServiceRunner> = OnceLock::new();

  define_windows_service!(ffi_service_main, service_main);

  pub fn run(runner: ServiceRunner) -> anyhow::Result<()> {
    let _ = RUNNER.set(runner);
    service_dispatcher::start(SERVICE_NAME, ffi_service_main)?;
    Ok(())
  }

  fn build_status(state: ServiceState, exit_code: ServiceExitCode) -> ServiceStatus {
    let controls_accepted = match state {
      ServiceState::Running => ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
      _ => ServiceControlAccept::empty(),
    };

    ServiceStatus {
      service_type: ServiceType::OWN_PROCESS,
      current_state: state,
      controls_accepted,
      exit_code,
      checkpoint: 0,
      wait_hint: Duration::default(),
      process_id: None,
    }
  }

  fn execute_lifecycle<F, R>(set_status: Arc<F>, shutdown_rx: oneshot::Receiver<()>, runner: R)
  where
    F: Fn(ServiceStatus) + Send + Sync + 'static,
    R: FnOnce(oneshot::Receiver<()>, Box<dyn FnOnce() + Send>) -> anyhow::Result<()>,
  {
    set_status(build_status(
      ServiceState::StartPending,
      ServiceExitCode::Win32(0),
    ));

    let ready_status = Arc::clone(&set_status);
    let on_ready: Box<dyn FnOnce() + Send> = Box::new(move || {
      ready_status(build_status(
        ServiceState::Running,
        ServiceExitCode::Win32(0),
      ));
    });

    let exit_code = match runner(shutdown_rx, on_ready) {
      Ok(()) => ServiceExitCode::Win32(0),
      Err(err) => {
        error!("Windows service exited with error: {:#}", err);
        ServiceExitCode::ServiceSpecific(1)
      }
    };

    set_status(build_status(ServiceState::Stopped, exit_code));
  }

  fn service_main(_args: Vec<OsString>) {
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let shutdown_tx = std::sync::Mutex::new(Some(shutdown_tx));

    let status_handle = match service_control_handler::register(
      SERVICE_NAME,
      move |control_event| match control_event {
        ServiceControl::Stop | ServiceControl::Shutdown => {
          if let Ok(mut guard) = shutdown_tx.lock()
            && let Some(tx) = guard.take()
          {
            let _ = tx.send(());
          }
          ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
      },
    ) {
      Ok(handle) => handle,
      Err(_) => return,
    };

    let set_status = Arc::new(move |status: ServiceStatus| {
      let _ = status_handle.set_service_status(status);
    });

    if let Some(runner) = RUNNER.get().copied() {
      execute_lifecycle(set_status, shutdown_rx, runner);
    } else {
      set_status(build_status(
        ServiceState::Stopped,
        ServiceExitCode::ServiceSpecific(1),
      ));
    }
  }

  #[cfg(test)]
  mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn reports_start_pending_then_running_then_stopped_on_success() {
      let events = Arc::new(Mutex::new(Vec::new()));
      let recorded = Arc::clone(&events);
      let set_status = Arc::new(move |status: ServiceStatus| {
        recorded
          .lock()
          .unwrap()
          .push((status.current_state, status.exit_code));
      });

      let (_tx, rx) = oneshot::channel();
      execute_lifecycle(set_status, rx, |_rx, on_ready| {
        on_ready();
        Ok(())
      });

      let events = events.lock().unwrap();
      assert_eq!(
        *events,
        vec![
          (ServiceState::StartPending, ServiceExitCode::Win32(0)),
          (ServiceState::Running, ServiceExitCode::Win32(0)),
          (ServiceState::Stopped, ServiceExitCode::Win32(0)),
        ]
      );
    }

    #[test]
    fn reports_service_specific_error_and_never_running_if_startup_fails() {
      let events = Arc::new(Mutex::new(Vec::new()));
      let recorded = Arc::clone(&events);
      let set_status = Arc::new(move |status: ServiceStatus| {
        recorded
          .lock()
          .unwrap()
          .push((status.current_state, status.exit_code));
      });

      let (_tx, rx) = oneshot::channel();
      execute_lifecycle(set_status, rx, |_rx, _on_ready| {
        Err(anyhow::anyhow!("bind failed"))
      });

      let events = events.lock().unwrap();
      assert_eq!(
        *events,
        vec![
          (ServiceState::StartPending, ServiceExitCode::Win32(0)),
          (ServiceState::Stopped, ServiceExitCode::ServiceSpecific(1)),
        ]
      );
    }

    #[test]
    fn reports_service_specific_error_if_server_fails_after_running() {
      let events = Arc::new(Mutex::new(Vec::new()));
      let recorded = Arc::clone(&events);
      let set_status = Arc::new(move |status: ServiceStatus| {
        recorded
          .lock()
          .unwrap()
          .push((status.current_state, status.exit_code));
      });

      let (_tx, rx) = oneshot::channel();
      execute_lifecycle(set_status, rx, |_rx, on_ready| {
        on_ready();
        Err(anyhow::anyhow!("runtime error"))
      });

      let events = events.lock().unwrap();
      assert_eq!(
        *events,
        vec![
          (ServiceState::StartPending, ServiceExitCode::Win32(0)),
          (ServiceState::Running, ServiceExitCode::Win32(0)),
          (ServiceState::Stopped, ServiceExitCode::ServiceSpecific(1)),
        ]
      );
    }
  }
}
