//! The stack storage the Win32 ACL calls write into, and the caps that size it.
//!
//! Split out of the crate root as a pure move; the root imports the types back for the ACL
//! builder and the read-back.

/// `SECURITY_MAX_SID_SIZE`: the documented upper bound on a SID that fits in a struct.
pub(super) const MAX_SID_SIZE: usize = 68;

/// An ACL built for at most two ACEs fits inside this with room to spare; the Windows ACL functions
/// require DWORD alignment, which the `align(8)` supplies.
pub(super) const ACL_STORAGE_BYTES: usize = 1024;

/// A SID copied into stack storage. The Win32 calls read it; nothing here returns it.
#[repr(C, align(4))]
pub(super) struct SidStorage(pub(super) [u8; MAX_SID_SIZE]);

/// An ACL in stack storage, valid for the duration of one `SetNamedSecurityInfoW`.
#[repr(C, align(8))]
pub(super) struct AclStorage(pub(super) [u8; ACL_STORAGE_BYTES]);
