//! The parts of `trip` other programs build on: the local model, the agent and its jobs,
//! and the logo (its geometry and intro, shared with the desktop's screens).
//! `tripppin-ui` (the orb) uses the same agent as the terminal.

pub mod agent;
pub mod apk;
pub mod apps;
pub mod automations;
pub mod autoupdate;
pub mod builtins;
pub mod caps;
pub mod check;
pub mod daemon;
pub mod diag;
pub mod dictate;
pub mod idle;
pub mod install;
pub mod jobs;
pub mod logo;
pub mod logo_art;
pub mod markdown;
pub mod model;
pub mod models;
pub mod paths;
pub mod permissions;
pub mod providers;
pub mod quiet;
pub mod rootcmd;
pub mod session;
pub mod settingsreg;
pub mod skills;
pub mod steps;
pub mod store;
pub mod sysx;
pub mod term;
pub mod timex;
pub mod tools;
pub mod trippers;
pub mod tui;
pub mod voice;
pub mod web;
pub mod webwidget;
pub mod widgetdata;
pub mod widgetgrid;
pub mod widgetjs;
pub mod widgets;
pub mod widgetspec;
pub mod widgetsrc;
