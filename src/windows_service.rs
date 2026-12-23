#[cfg(windows)]
pub mod imp {
  use std::{ffi::OsString, sync::OnceLock, time::Duration};
  use tokio::sync::oneshot;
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
  static RUNNER: OnceLock<fn(oneshot::Receiver<()>)> = OnceLock::new();

  define_windows_service!(ffi_service_main, service_main);

  pub fn run(runner: fn(oneshot::Receiver<()>)) -> anyhow::Result<()> {
    let _ = RUNNER.set(runner);
    service_dispatcher::start(SERVICE_NAME, ffi_service_main)?;
    Ok(())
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

    let _ = status_handle.set_service_status(ServiceStatus {
      service_type: ServiceType::OWN_PROCESS,
      current_state: ServiceState::Running,
      controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
      exit_code: ServiceExitCode::Win32(0),
      checkpoint: 0,
      wait_hint: Duration::default(),
      process_id: None,
    });

    if let Some(runner) = RUNNER.get() {
      runner(shutdown_rx);
    }

    let _ = status_handle.set_service_status(ServiceStatus {
      service_type: ServiceType::OWN_PROCESS,
      current_state: ServiceState::Stopped,
      controls_accepted: ServiceControlAccept::empty(),
      exit_code: ServiceExitCode::Win32(0),
      checkpoint: 0,
      wait_hint: Duration::default(),
      process_id: None,
    });
  }
}
