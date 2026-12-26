use minijinja::{Environment, Value};
use std::sync::Arc;

pub struct Templates {
  env: Arc<Environment<'static>>,
}

impl Templates {
  pub fn new() -> anyhow::Result<Self> {
    let mut env = Environment::new();

    env.add_template("base.html", include_str!("../templates/base.html"))?;
    env.add_template("login.html", include_str!("../templates/login.html"))?;
    env.add_template(
      "mfa_verify.html",
      include_str!("../templates/mfa_verify.html"),
    )?;
    env.add_template(
      "dashboard.html",
      include_str!("../templates/dashboard.html"),
    )?;
    env.add_template(
      "public_dashboard.html",
      include_str!("../templates/public_dashboard.html"),
    )?;
    env.add_template("sites.html", include_str!("../templates/sites.html"))?;
    env.add_template("settings.html", include_str!("../templates/settings.html"))?;
    env.add_template(
      "partials/metrics.html",
      include_str!("../templates/partials/metrics.html"),
    )?;
    env.add_template(
      "partials/chart.html",
      include_str!("../templates/partials/chart.html"),
    )?;
    env.add_template(
      "partials/pages.html",
      include_str!("../templates/partials/pages.html"),
    )?;
    env.add_template(
      "partials/referrers.html",
      include_str!("../templates/partials/referrers.html"),
    )?;
    env.add_template(
      "partials/countries.html",
      include_str!("../templates/partials/countries.html"),
    )?;
    env.add_template(
      "partials/devices.html",
      include_str!("../templates/partials/devices.html"),
    )?;
    env.add_template(
      "partials/utm.html",
      include_str!("../templates/partials/utm.html"),
    )?;
    env.add_template(
      "partials/events.html",
      include_str!("../templates/partials/events.html"),
    )?;

    env.add_filter("default", |value: Value, default: Value| -> Value {
      if value.is_undefined() || value.is_none() {
        default
      } else {
        value
      }
    });

    Ok(Self { env: Arc::new(env) })
  }

  pub fn render(&self, name: &str, ctx: Value) -> Result<String, minijinja::Error> {
    let tmpl = self.env.get_template(name)?;
    tmpl.render(ctx)
  }
}
