//! File transfer over FTP, FTPS and SFTP: the core taken over from OSULZER FTP (connections,
//! transfer queue, learned connection pool) and the file tab.

pub mod convert;
pub mod diag;
pub mod forms;
pub mod local;
pub mod model;
pub mod pool;
pub mod remote;
pub mod session;
pub mod state;
pub mod trail;
pub mod tree;
pub mod view;
pub mod dialogs;
pub mod queue;
