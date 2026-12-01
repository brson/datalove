//! Interpreter errors.

/// Interpreter error.
#[derive(Debug)]
pub enum InterpError {
    /// Runtime error.
    RuntimeError(String),
    /// The stack ran out: the frame stack reached its limit, or the native
    /// stack a call recursed on, the IR walker's or compiled code's, did.
    StackOverflow,
}

impl std::fmt::Display for InterpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InterpError::RuntimeError(message) => f.write_str(message),
            InterpError::StackOverflow => f.write_str("stack overflow"),
        }
    }
}

impl std::error::Error for InterpError {}

impl InterpError {
    /// A runtime call's status as a result: a failure is an error saying why,
    /// as the runtime was told (`dtlv_rti_fail`).
    ///
    /// # Safety
    ///
    /// `rt` must be the live runtime the call was made on.
    pub(crate) unsafe fn from_status(
        rt: datalove_rt::c::LocalRtHandle,
        status: datalove_rt::c::RtStatus,
    ) -> Result<(), InterpError> {
        match status {
            datalove_rt::c::RtStatus::Ok => Ok(()),
            datalove_rt::c::RtStatus::Error => Err(InterpError::RuntimeError(unsafe { datalove_rt::c::take_failure(rt) })),
        }
    }

    /// What a runtime allocation gave, or the error saying why it gave
    /// nothing.
    ///
    /// # Safety
    ///
    /// `rt` must be the live runtime the allocation was made on.
    pub(crate) unsafe fn allocated(rt: datalove_rt::c::LocalRtHandle, ptr: *mut u8) -> Result<*mut u8, InterpError> {
        match ptr.is_null() {
            true => Err(InterpError::RuntimeError(unsafe { datalove_rt::c::take_failure(rt) })),
            false => Ok(ptr),
        }
    }
}
