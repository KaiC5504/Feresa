//! Lets the saving of the sign-ins wait for the disk on other threads.

use feresa_shell::browser::sign_ins::{self, Around, Job};
use tauri::AppHandle;

use super::main_thread::aside;
use super::pages;

pub use sign_ins::{Found, find};

pub type SignIns = sign_ins::SignIns<OffMain>;

pub struct OffMain(pub AppHandle);

impl Around for OffMain {
    type Told = Box<dyn FnOnce(bool)>;

    fn aside(&self, job: Job) {
        aside(
            &self.0,
            move || job.run(),
            |ran| pages::here(move |pages| pages.sign_ins.ran(ran)),
        );
    }

    fn tell(&self, told: Self::Told, saved: bool) {
        pages::here(move |_| told(saved));
    }
}
