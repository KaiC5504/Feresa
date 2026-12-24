//! Files that go to the PC and that come from it.

use feresa_phone_protocol::PcFolders;

use crate::{NewFile, Phone, PhoneError, Transfer};

#[uniffi::export]
impl Phone {
    /// Newest first.
    pub fn transfers(&self) -> Vec<Transfer> {
        Vec::new()
    }

    /// Where files from the PC go. None are fetched before this is called.
    pub fn receive_into(&self, _folder: String) {}

    /// Takes the files in and sends them once those before them are through, into `folder` on the
    /// PC or its Downloads; answers the transfer's id. It goes on by itself on every connection.
    pub async fn send_files(
        &self,
        _files: Vec<NewFile>,
        _folder: Option<String>,
    ) -> Result<String, PhoneError> {
        Err(PhoneError::OutOfReach)
    }

    /// Calls it off if it is not over, and takes it off the list. What has come stays.
    pub fn drop_transfer(&self, _id: String) {}

    /// The app has done with what came all it wanted to.
    pub fn took_in(&self, _id: String) {}

    /// While on, files go on moving with the app off the screen.
    pub fn keep_moving(&self, _on: bool) {}

    /// The folders in one of the PC's, or in its Downloads.
    pub async fn folders(&self, _path: Option<String>) -> Result<PcFolders, PhoneError> {
        Err(PhoneError::OutOfReach)
    }
}
