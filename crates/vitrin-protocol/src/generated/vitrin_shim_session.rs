// SPDX-License-Identifier: Apache-2.0
//
// GENERATED FILE -- DO NOT EDIT BY HAND.
//
// Source: protocol/vitrin-v0.xml
// Regenerate with: cargo xtask codegen

//! Interface `vitrin_shim_session`, version 2.
//!
//! shim connection bootstrap

pub const INTERFACE_NAME: &str = "vitrin_shim_session";
pub const INTERFACE_VERSION: u32 = 2;

pub mod requests {

    /// Request `create_surface` (opcode 0) on `vitrin_shim_session`.
    ///
    /// create a surface for the app's content
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct CreateSurface {
        /// the new surface (new_id: vitrin_shim_surface)
        pub surface: u32,
    }

    impl CreateSurface {
        pub const OPCODE: u8 = 0;
        pub const HAS_FD: bool = false;
        /// First protocol version at which this message is defined (`message/@since`);
        /// this opcode is not defined on a connection whose negotiated version is
        /// lower, where using it is fatal `invalid_opcode`.
        pub const SINCE: u32 = 1;

        /// Encode into a complete frame (header + argument payload). The fd
        /// argument, if this message has one, is not written here -- send it
        /// out-of-band via `SCM_RIGHTS` alongside these bytes.
        pub fn encode(&self, object_id: u32) -> Vec<u8> {
            let mut out = Vec::new();
            crate::wire::FrameHeader {
                object_id,
                size: 0,
                opcode: Self::OPCODE,
                fd_count: Self::HAS_FD as u8,
            }
            .encode_with_placeholder_size(&mut out);
            crate::wire::write_uint(&mut out, self.surface);
            crate::wire::patch_size(&mut out);
            out
        }

        /// Decode a complete frame (header + argument payload) plus, iff
        /// `Self::HAS_FD`, the fd received alongside it out-of-band. Returns the
        /// frame's `object_id` (routing data the caller's dispatcher needs)
        /// alongside the decoded message.
        ///
        /// `docs/protocol/00-conventions.md` 2.4/5.2 define `fd_violation` as two
        /// independent disjuncts, both checked here: the header's own `fd_count`
        /// byte disagreeing with this message's signature, and the out-of-band
        /// `fd` parameter disagreeing with it. A hostile or buggy peer can make
        /// either one lie without the other, so neither check substitutes for
        /// the other.
        ///
        /// The header's `opcode` and `size` fields are validated in the same
        /// defense-in-depth spirit: the dispatcher already selected this message
        /// type by opcode and delimited the frame by size, but a dispatcher bug
        /// (or a header whose size field lies about the delivered byte count,
        /// fatal `oversized` per conventions 2.1) must surface as an error here,
        /// not as a silently mis-decoded message.
        ///
        /// `fd` may be any type that owns a descriptor. It is converted only
        /// once the whole frame has been accepted, so on every error the
        /// caller's own type is what gets dropped: a receiver that must not
        /// close a peer's descriptor in place can say so with its type.
        pub fn decode(
            bytes: &[u8],
            fd: Option<impl Into<std::os::fd::OwnedFd>>,
        ) -> Result<(u32, Self), crate::error::DecodeError> {
            if fd.is_some() != Self::HAS_FD {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: fd.is_some() as u8,
                });
            }
            let header = crate::wire::FrameHeader::decode(bytes)?;
            if header.opcode != Self::OPCODE {
                return Err(crate::error::DecodeError::OpcodeMismatch {
                    expected: Self::OPCODE,
                    actual: header.opcode,
                });
            }
            if header.size as usize != bytes.len() {
                return Err(crate::error::DecodeError::SizeMismatch {
                    declared: header.size,
                    actual: bytes.len(),
                });
            }
            if header.fd_count != Self::HAS_FD as u8 {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: header.fd_count,
                });
            }
            #[allow(unused_mut)]
            let mut pos = crate::wire::HEADER_LEN;
            let surface = crate::wire::read_uint(bytes, &mut pos)?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((header.object_id, CreateSurface { surface }))
        }
    }

    /// Request `get_seat` (opcode 1) on `vitrin_shim_session`.
    ///
    /// mint the session's input-delivery object
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct GetSeat {
        /// the new seat (new_id: vitrin_shim_seat)
        pub seat: u32,
    }

    impl GetSeat {
        pub const OPCODE: u8 = 1;
        pub const HAS_FD: bool = false;
        /// First protocol version at which this message is defined (`message/@since`);
        /// this opcode is not defined on a connection whose negotiated version is
        /// lower, where using it is fatal `invalid_opcode`.
        pub const SINCE: u32 = 1;

        /// Encode into a complete frame (header + argument payload). The fd
        /// argument, if this message has one, is not written here -- send it
        /// out-of-band via `SCM_RIGHTS` alongside these bytes.
        pub fn encode(&self, object_id: u32) -> Vec<u8> {
            let mut out = Vec::new();
            crate::wire::FrameHeader {
                object_id,
                size: 0,
                opcode: Self::OPCODE,
                fd_count: Self::HAS_FD as u8,
            }
            .encode_with_placeholder_size(&mut out);
            crate::wire::write_uint(&mut out, self.seat);
            crate::wire::patch_size(&mut out);
            out
        }

        /// Decode a complete frame (header + argument payload) plus, iff
        /// `Self::HAS_FD`, the fd received alongside it out-of-band. Returns the
        /// frame's `object_id` (routing data the caller's dispatcher needs)
        /// alongside the decoded message.
        ///
        /// `docs/protocol/00-conventions.md` 2.4/5.2 define `fd_violation` as two
        /// independent disjuncts, both checked here: the header's own `fd_count`
        /// byte disagreeing with this message's signature, and the out-of-band
        /// `fd` parameter disagreeing with it. A hostile or buggy peer can make
        /// either one lie without the other, so neither check substitutes for
        /// the other.
        ///
        /// The header's `opcode` and `size` fields are validated in the same
        /// defense-in-depth spirit: the dispatcher already selected this message
        /// type by opcode and delimited the frame by size, but a dispatcher bug
        /// (or a header whose size field lies about the delivered byte count,
        /// fatal `oversized` per conventions 2.1) must surface as an error here,
        /// not as a silently mis-decoded message.
        ///
        /// `fd` may be any type that owns a descriptor. It is converted only
        /// once the whole frame has been accepted, so on every error the
        /// caller's own type is what gets dropped: a receiver that must not
        /// close a peer's descriptor in place can say so with its type.
        pub fn decode(
            bytes: &[u8],
            fd: Option<impl Into<std::os::fd::OwnedFd>>,
        ) -> Result<(u32, Self), crate::error::DecodeError> {
            if fd.is_some() != Self::HAS_FD {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: fd.is_some() as u8,
                });
            }
            let header = crate::wire::FrameHeader::decode(bytes)?;
            if header.opcode != Self::OPCODE {
                return Err(crate::error::DecodeError::OpcodeMismatch {
                    expected: Self::OPCODE,
                    actual: header.opcode,
                });
            }
            if header.size as usize != bytes.len() {
                return Err(crate::error::DecodeError::SizeMismatch {
                    declared: header.size,
                    actual: bytes.len(),
                });
            }
            if header.fd_count != Self::HAS_FD as u8 {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: header.fd_count,
                });
            }
            #[allow(unused_mut)]
            let mut pos = crate::wire::HEADER_LEN;
            let seat = crate::wire::read_uint(bytes, &mut pos)?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((header.object_id, GetSeat { seat }))
        }
    }

    /// Request `selection` (opcode 2) on `vitrin_shim_session`.
    ///
    /// answer request_selection with the app's current selection
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Selection {
        /// the serial of the request_selection being answered
        pub serial: u32,
        /// whether data follows, and why not
        pub status: crate::generated::vitrin_shim_session::SelectionStatus,
        /// MIME type of data, empty unless status is ok (max 32 bytes)
        pub mime: String,
        /// the selection as UTF-8, empty unless status is ok (max 61440 bytes)
        pub data: String,
    }

    impl Selection {
        pub const OPCODE: u8 = 2;
        pub const HAS_FD: bool = false;
        /// First protocol version at which this message is defined (`message/@since`);
        /// this opcode is not defined on a connection whose negotiated version is
        /// lower, where using it is fatal `invalid_opcode`.
        pub const SINCE: u32 = 2;

        /// Encode into a complete frame (header + argument payload). The fd
        /// argument, if this message has one, is not written here -- send it
        /// out-of-band via `SCM_RIGHTS` alongside these bytes.
        pub fn encode(&self, object_id: u32) -> Vec<u8> {
            let mut out = Vec::new();
            crate::wire::FrameHeader {
                object_id,
                size: 0,
                opcode: Self::OPCODE,
                fd_count: Self::HAS_FD as u8,
            }
            .encode_with_placeholder_size(&mut out);
            crate::wire::write_uint(&mut out, self.serial);
            crate::wire::write_uint(&mut out, self.status.to_wire());
            crate::wire::write_string(&mut out, &self.mime, 32);
            crate::wire::write_string(&mut out, &self.data, 61440);
            crate::wire::patch_size(&mut out);
            out
        }

        /// Decode a complete frame (header + argument payload) plus, iff
        /// `Self::HAS_FD`, the fd received alongside it out-of-band. Returns the
        /// frame's `object_id` (routing data the caller's dispatcher needs)
        /// alongside the decoded message.
        ///
        /// `docs/protocol/00-conventions.md` 2.4/5.2 define `fd_violation` as two
        /// independent disjuncts, both checked here: the header's own `fd_count`
        /// byte disagreeing with this message's signature, and the out-of-band
        /// `fd` parameter disagreeing with it. A hostile or buggy peer can make
        /// either one lie without the other, so neither check substitutes for
        /// the other.
        ///
        /// The header's `opcode` and `size` fields are validated in the same
        /// defense-in-depth spirit: the dispatcher already selected this message
        /// type by opcode and delimited the frame by size, but a dispatcher bug
        /// (or a header whose size field lies about the delivered byte count,
        /// fatal `oversized` per conventions 2.1) must surface as an error here,
        /// not as a silently mis-decoded message.
        ///
        /// `fd` may be any type that owns a descriptor. It is converted only
        /// once the whole frame has been accepted, so on every error the
        /// caller's own type is what gets dropped: a receiver that must not
        /// close a peer's descriptor in place can say so with its type.
        pub fn decode(
            bytes: &[u8],
            fd: Option<impl Into<std::os::fd::OwnedFd>>,
        ) -> Result<(u32, Self), crate::error::DecodeError> {
            if fd.is_some() != Self::HAS_FD {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: fd.is_some() as u8,
                });
            }
            let header = crate::wire::FrameHeader::decode(bytes)?;
            if header.opcode != Self::OPCODE {
                return Err(crate::error::DecodeError::OpcodeMismatch {
                    expected: Self::OPCODE,
                    actual: header.opcode,
                });
            }
            if header.size as usize != bytes.len() {
                return Err(crate::error::DecodeError::SizeMismatch {
                    declared: header.size,
                    actual: bytes.len(),
                });
            }
            if header.fd_count != Self::HAS_FD as u8 {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: header.fd_count,
                });
            }
            #[allow(unused_mut)]
            let mut pos = crate::wire::HEADER_LEN;
            let serial = crate::wire::read_uint(bytes, &mut pos)?;
            let status = crate::generated::vitrin_shim_session::SelectionStatus::from_wire(
                crate::wire::read_uint(bytes, &mut pos)?,
            )?;
            let mime = crate::wire::read_string(bytes, &mut pos, 32)?;
            let data = crate::wire::read_string(bytes, &mut pos, 61440)?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((
                header.object_id,
                Selection {
                    serial,
                    status,
                    mime,
                    data,
                },
            ))
        }
    }

    /// Request `pointer_constraint` (opcode 3) on `vitrin_shim_session`.
    ///
    /// ask the core to lock or confine the pointer to a surface
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct PointerConstraint {
        /// shim-minted; names the answer this ask expects
        pub serial: u32,
        /// the surface the constraint applies to; MUST be null when kind is none (object: vitrin_shim_surface)
        pub surface: Option<u32>,
        /// lock, confine, or none to withdraw
        pub kind: crate::generated::vitrin_shim_session::PointerConstraintKind,
        /// oneshot or persistent; ignored when kind is none
        pub lifetime: crate::generated::vitrin_shim_session::PointerConstraintLifetime,
        /// region origin x, surface-local pixels
        pub x: i32,
        /// region origin y, surface-local pixels
        pub y: i32,
        /// region width; zero with height zero means the whole surface
        pub width: u32,
        /// region height; zero with width zero means the whole surface
        pub height: u32,
    }

    impl PointerConstraint {
        pub const OPCODE: u8 = 3;
        pub const HAS_FD: bool = false;
        /// First protocol version at which this message is defined (`message/@since`);
        /// this opcode is not defined on a connection whose negotiated version is
        /// lower, where using it is fatal `invalid_opcode`.
        pub const SINCE: u32 = 2;

        /// Encode into a complete frame (header + argument payload). The fd
        /// argument, if this message has one, is not written here -- send it
        /// out-of-band via `SCM_RIGHTS` alongside these bytes.
        pub fn encode(&self, object_id: u32) -> Vec<u8> {
            let mut out = Vec::new();
            crate::wire::FrameHeader {
                object_id,
                size: 0,
                opcode: Self::OPCODE,
                fd_count: Self::HAS_FD as u8,
            }
            .encode_with_placeholder_size(&mut out);
            crate::wire::write_uint(&mut out, self.serial);
            crate::wire::write_uint(&mut out, self.surface.unwrap_or(0));
            crate::wire::write_uint(&mut out, self.kind.to_wire());
            crate::wire::write_uint(&mut out, self.lifetime.to_wire());
            crate::wire::write_int(&mut out, self.x);
            crate::wire::write_int(&mut out, self.y);
            crate::wire::write_uint(&mut out, self.width);
            crate::wire::write_uint(&mut out, self.height);
            crate::wire::patch_size(&mut out);
            out
        }

        /// Decode a complete frame (header + argument payload) plus, iff
        /// `Self::HAS_FD`, the fd received alongside it out-of-band. Returns the
        /// frame's `object_id` (routing data the caller's dispatcher needs)
        /// alongside the decoded message.
        ///
        /// `docs/protocol/00-conventions.md` 2.4/5.2 define `fd_violation` as two
        /// independent disjuncts, both checked here: the header's own `fd_count`
        /// byte disagreeing with this message's signature, and the out-of-band
        /// `fd` parameter disagreeing with it. A hostile or buggy peer can make
        /// either one lie without the other, so neither check substitutes for
        /// the other.
        ///
        /// The header's `opcode` and `size` fields are validated in the same
        /// defense-in-depth spirit: the dispatcher already selected this message
        /// type by opcode and delimited the frame by size, but a dispatcher bug
        /// (or a header whose size field lies about the delivered byte count,
        /// fatal `oversized` per conventions 2.1) must surface as an error here,
        /// not as a silently mis-decoded message.
        ///
        /// `fd` may be any type that owns a descriptor. It is converted only
        /// once the whole frame has been accepted, so on every error the
        /// caller's own type is what gets dropped: a receiver that must not
        /// close a peer's descriptor in place can say so with its type.
        pub fn decode(
            bytes: &[u8],
            fd: Option<impl Into<std::os::fd::OwnedFd>>,
        ) -> Result<(u32, Self), crate::error::DecodeError> {
            if fd.is_some() != Self::HAS_FD {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: fd.is_some() as u8,
                });
            }
            let header = crate::wire::FrameHeader::decode(bytes)?;
            if header.opcode != Self::OPCODE {
                return Err(crate::error::DecodeError::OpcodeMismatch {
                    expected: Self::OPCODE,
                    actual: header.opcode,
                });
            }
            if header.size as usize != bytes.len() {
                return Err(crate::error::DecodeError::SizeMismatch {
                    declared: header.size,
                    actual: bytes.len(),
                });
            }
            if header.fd_count != Self::HAS_FD as u8 {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: header.fd_count,
                });
            }
            #[allow(unused_mut)]
            let mut pos = crate::wire::HEADER_LEN;
            let serial = crate::wire::read_uint(bytes, &mut pos)?;
            let surface = crate::wire::read_uint(bytes, &mut pos)?;
            let surface = if surface == 0 { None } else { Some(surface) };
            let kind = crate::generated::vitrin_shim_session::PointerConstraintKind::from_wire(
                crate::wire::read_uint(bytes, &mut pos)?,
            )?;
            let lifetime =
                crate::generated::vitrin_shim_session::PointerConstraintLifetime::from_wire(
                    crate::wire::read_uint(bytes, &mut pos)?,
                )?;
            let x = crate::wire::read_int(bytes, &mut pos)?;
            let y = crate::wire::read_int(bytes, &mut pos)?;
            let width = crate::wire::read_uint(bytes, &mut pos)?;
            let height = crate::wire::read_uint(bytes, &mut pos)?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((
                header.object_id,
                PointerConstraint {
                    serial,
                    surface,
                    kind,
                    lifetime,
                    x,
                    y,
                    width,
                    height,
                },
            ))
        }
    }

    /// Request `idle_inhibit` (opcode 4) on `vitrin_shim_session`.
    ///
    /// ask the core not to blank this realm's screen while it is being watched
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct IdleInhibit {
        /// the surface whose content asks to stay visible; MUST be null when state is released (object: vitrin_shim_surface)
        pub surface: Option<u32>,
        /// whether this realm is holding an idle inhibit
        pub state: crate::generated::vitrin_shim_session::IdleInhibitState,
    }

    impl IdleInhibit {
        pub const OPCODE: u8 = 4;
        pub const HAS_FD: bool = false;
        /// First protocol version at which this message is defined (`message/@since`);
        /// this opcode is not defined on a connection whose negotiated version is
        /// lower, where using it is fatal `invalid_opcode`.
        pub const SINCE: u32 = 2;

        /// Encode into a complete frame (header + argument payload). The fd
        /// argument, if this message has one, is not written here -- send it
        /// out-of-band via `SCM_RIGHTS` alongside these bytes.
        pub fn encode(&self, object_id: u32) -> Vec<u8> {
            let mut out = Vec::new();
            crate::wire::FrameHeader {
                object_id,
                size: 0,
                opcode: Self::OPCODE,
                fd_count: Self::HAS_FD as u8,
            }
            .encode_with_placeholder_size(&mut out);
            crate::wire::write_uint(&mut out, self.surface.unwrap_or(0));
            crate::wire::write_uint(&mut out, self.state.to_wire());
            crate::wire::patch_size(&mut out);
            out
        }

        /// Decode a complete frame (header + argument payload) plus, iff
        /// `Self::HAS_FD`, the fd received alongside it out-of-band. Returns the
        /// frame's `object_id` (routing data the caller's dispatcher needs)
        /// alongside the decoded message.
        ///
        /// `docs/protocol/00-conventions.md` 2.4/5.2 define `fd_violation` as two
        /// independent disjuncts, both checked here: the header's own `fd_count`
        /// byte disagreeing with this message's signature, and the out-of-band
        /// `fd` parameter disagreeing with it. A hostile or buggy peer can make
        /// either one lie without the other, so neither check substitutes for
        /// the other.
        ///
        /// The header's `opcode` and `size` fields are validated in the same
        /// defense-in-depth spirit: the dispatcher already selected this message
        /// type by opcode and delimited the frame by size, but a dispatcher bug
        /// (or a header whose size field lies about the delivered byte count,
        /// fatal `oversized` per conventions 2.1) must surface as an error here,
        /// not as a silently mis-decoded message.
        ///
        /// `fd` may be any type that owns a descriptor. It is converted only
        /// once the whole frame has been accepted, so on every error the
        /// caller's own type is what gets dropped: a receiver that must not
        /// close a peer's descriptor in place can say so with its type.
        pub fn decode(
            bytes: &[u8],
            fd: Option<impl Into<std::os::fd::OwnedFd>>,
        ) -> Result<(u32, Self), crate::error::DecodeError> {
            if fd.is_some() != Self::HAS_FD {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: fd.is_some() as u8,
                });
            }
            let header = crate::wire::FrameHeader::decode(bytes)?;
            if header.opcode != Self::OPCODE {
                return Err(crate::error::DecodeError::OpcodeMismatch {
                    expected: Self::OPCODE,
                    actual: header.opcode,
                });
            }
            if header.size as usize != bytes.len() {
                return Err(crate::error::DecodeError::SizeMismatch {
                    declared: header.size,
                    actual: bytes.len(),
                });
            }
            if header.fd_count != Self::HAS_FD as u8 {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: header.fd_count,
                });
            }
            #[allow(unused_mut)]
            let mut pos = crate::wire::HEADER_LEN;
            let surface = crate::wire::read_uint(bytes, &mut pos)?;
            let surface = if surface == 0 { None } else { Some(surface) };
            let state = crate::generated::vitrin_shim_session::IdleInhibitState::from_wire(
                crate::wire::read_uint(bytes, &mut pos)?,
            )?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((header.object_id, IdleInhibit { surface, state }))
        }
    }
}

pub mod events {

    /// Event `configure` (opcode 0) on `vitrin_shim_session`.
    ///
    /// realm identity and view geometry
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Configure {
        /// realm identity assigned at fork (max 64 bytes)
        pub realm: String,
        /// realm-view width in pixels
        pub width: u32,
        /// realm-view height in pixels
        pub height: u32,
    }

    impl Configure {
        pub const OPCODE: u8 = 0;
        pub const HAS_FD: bool = false;
        /// First protocol version at which this message is defined (`message/@since`);
        /// this opcode is not defined on a connection whose negotiated version is
        /// lower, where using it is fatal `invalid_opcode`.
        pub const SINCE: u32 = 1;

        /// Encode into a complete frame (header + argument payload). The fd
        /// argument, if this message has one, is not written here -- send it
        /// out-of-band via `SCM_RIGHTS` alongside these bytes.
        pub fn encode(&self, object_id: u32) -> Vec<u8> {
            let mut out = Vec::new();
            crate::wire::FrameHeader {
                object_id,
                size: 0,
                opcode: Self::OPCODE,
                fd_count: Self::HAS_FD as u8,
            }
            .encode_with_placeholder_size(&mut out);
            crate::wire::write_string(&mut out, &self.realm, 64);
            crate::wire::write_uint(&mut out, self.width);
            crate::wire::write_uint(&mut out, self.height);
            crate::wire::patch_size(&mut out);
            out
        }

        /// Decode a complete frame (header + argument payload) plus, iff
        /// `Self::HAS_FD`, the fd received alongside it out-of-band. Returns the
        /// frame's `object_id` (routing data the caller's dispatcher needs)
        /// alongside the decoded message.
        ///
        /// `docs/protocol/00-conventions.md` 2.4/5.2 define `fd_violation` as two
        /// independent disjuncts, both checked here: the header's own `fd_count`
        /// byte disagreeing with this message's signature, and the out-of-band
        /// `fd` parameter disagreeing with it. A hostile or buggy peer can make
        /// either one lie without the other, so neither check substitutes for
        /// the other.
        ///
        /// The header's `opcode` and `size` fields are validated in the same
        /// defense-in-depth spirit: the dispatcher already selected this message
        /// type by opcode and delimited the frame by size, but a dispatcher bug
        /// (or a header whose size field lies about the delivered byte count,
        /// fatal `oversized` per conventions 2.1) must surface as an error here,
        /// not as a silently mis-decoded message.
        ///
        /// `fd` may be any type that owns a descriptor. It is converted only
        /// once the whole frame has been accepted, so on every error the
        /// caller's own type is what gets dropped: a receiver that must not
        /// close a peer's descriptor in place can say so with its type.
        pub fn decode(
            bytes: &[u8],
            fd: Option<impl Into<std::os::fd::OwnedFd>>,
        ) -> Result<(u32, Self), crate::error::DecodeError> {
            if fd.is_some() != Self::HAS_FD {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: fd.is_some() as u8,
                });
            }
            let header = crate::wire::FrameHeader::decode(bytes)?;
            if header.opcode != Self::OPCODE {
                return Err(crate::error::DecodeError::OpcodeMismatch {
                    expected: Self::OPCODE,
                    actual: header.opcode,
                });
            }
            if header.size as usize != bytes.len() {
                return Err(crate::error::DecodeError::SizeMismatch {
                    declared: header.size,
                    actual: bytes.len(),
                });
            }
            if header.fd_count != Self::HAS_FD as u8 {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: header.fd_count,
                });
            }
            #[allow(unused_mut)]
            let mut pos = crate::wire::HEADER_LEN;
            let realm = crate::wire::read_string(bytes, &mut pos, 64)?;
            let width = crate::wire::read_uint(bytes, &mut pos)?;
            let height = crate::wire::read_uint(bytes, &mut pos)?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((
                header.object_id,
                Configure {
                    realm,
                    width,
                    height,
                },
            ))
        }
    }

    /// Event `request_selection` (opcode 1) on `vitrin_shim_session`.
    ///
    /// ask this realm for its current selection
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct RequestSelection {
        /// names the answer this request expects
        pub serial: u32,
    }

    impl RequestSelection {
        pub const OPCODE: u8 = 1;
        pub const HAS_FD: bool = false;
        /// First protocol version at which this message is defined (`message/@since`);
        /// this opcode is not defined on a connection whose negotiated version is
        /// lower, where using it is fatal `invalid_opcode`.
        pub const SINCE: u32 = 2;

        /// Encode into a complete frame (header + argument payload). The fd
        /// argument, if this message has one, is not written here -- send it
        /// out-of-band via `SCM_RIGHTS` alongside these bytes.
        pub fn encode(&self, object_id: u32) -> Vec<u8> {
            let mut out = Vec::new();
            crate::wire::FrameHeader {
                object_id,
                size: 0,
                opcode: Self::OPCODE,
                fd_count: Self::HAS_FD as u8,
            }
            .encode_with_placeholder_size(&mut out);
            crate::wire::write_uint(&mut out, self.serial);
            crate::wire::patch_size(&mut out);
            out
        }

        /// Decode a complete frame (header + argument payload) plus, iff
        /// `Self::HAS_FD`, the fd received alongside it out-of-band. Returns the
        /// frame's `object_id` (routing data the caller's dispatcher needs)
        /// alongside the decoded message.
        ///
        /// `docs/protocol/00-conventions.md` 2.4/5.2 define `fd_violation` as two
        /// independent disjuncts, both checked here: the header's own `fd_count`
        /// byte disagreeing with this message's signature, and the out-of-band
        /// `fd` parameter disagreeing with it. A hostile or buggy peer can make
        /// either one lie without the other, so neither check substitutes for
        /// the other.
        ///
        /// The header's `opcode` and `size` fields are validated in the same
        /// defense-in-depth spirit: the dispatcher already selected this message
        /// type by opcode and delimited the frame by size, but a dispatcher bug
        /// (or a header whose size field lies about the delivered byte count,
        /// fatal `oversized` per conventions 2.1) must surface as an error here,
        /// not as a silently mis-decoded message.
        ///
        /// `fd` may be any type that owns a descriptor. It is converted only
        /// once the whole frame has been accepted, so on every error the
        /// caller's own type is what gets dropped: a receiver that must not
        /// close a peer's descriptor in place can say so with its type.
        pub fn decode(
            bytes: &[u8],
            fd: Option<impl Into<std::os::fd::OwnedFd>>,
        ) -> Result<(u32, Self), crate::error::DecodeError> {
            if fd.is_some() != Self::HAS_FD {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: fd.is_some() as u8,
                });
            }
            let header = crate::wire::FrameHeader::decode(bytes)?;
            if header.opcode != Self::OPCODE {
                return Err(crate::error::DecodeError::OpcodeMismatch {
                    expected: Self::OPCODE,
                    actual: header.opcode,
                });
            }
            if header.size as usize != bytes.len() {
                return Err(crate::error::DecodeError::SizeMismatch {
                    declared: header.size,
                    actual: bytes.len(),
                });
            }
            if header.fd_count != Self::HAS_FD as u8 {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: header.fd_count,
                });
            }
            #[allow(unused_mut)]
            let mut pos = crate::wire::HEADER_LEN;
            let serial = crate::wire::read_uint(bytes, &mut pos)?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((header.object_id, RequestSelection { serial }))
        }
    }

    /// Event `offer_selection` (opcode 2) on `vitrin_shim_session`.
    ///
    /// offer the core-held clipboard to this realm
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct OfferSelection {
        /// MIME type of data (max 32 bytes)
        pub mime: String,
        /// the clipboard contents as UTF-8 (max 61440 bytes)
        pub data: String,
    }

    impl OfferSelection {
        pub const OPCODE: u8 = 2;
        pub const HAS_FD: bool = false;
        /// First protocol version at which this message is defined (`message/@since`);
        /// this opcode is not defined on a connection whose negotiated version is
        /// lower, where using it is fatal `invalid_opcode`.
        pub const SINCE: u32 = 2;

        /// Encode into a complete frame (header + argument payload). The fd
        /// argument, if this message has one, is not written here -- send it
        /// out-of-band via `SCM_RIGHTS` alongside these bytes.
        pub fn encode(&self, object_id: u32) -> Vec<u8> {
            let mut out = Vec::new();
            crate::wire::FrameHeader {
                object_id,
                size: 0,
                opcode: Self::OPCODE,
                fd_count: Self::HAS_FD as u8,
            }
            .encode_with_placeholder_size(&mut out);
            crate::wire::write_string(&mut out, &self.mime, 32);
            crate::wire::write_string(&mut out, &self.data, 61440);
            crate::wire::patch_size(&mut out);
            out
        }

        /// Decode a complete frame (header + argument payload) plus, iff
        /// `Self::HAS_FD`, the fd received alongside it out-of-band. Returns the
        /// frame's `object_id` (routing data the caller's dispatcher needs)
        /// alongside the decoded message.
        ///
        /// `docs/protocol/00-conventions.md` 2.4/5.2 define `fd_violation` as two
        /// independent disjuncts, both checked here: the header's own `fd_count`
        /// byte disagreeing with this message's signature, and the out-of-band
        /// `fd` parameter disagreeing with it. A hostile or buggy peer can make
        /// either one lie without the other, so neither check substitutes for
        /// the other.
        ///
        /// The header's `opcode` and `size` fields are validated in the same
        /// defense-in-depth spirit: the dispatcher already selected this message
        /// type by opcode and delimited the frame by size, but a dispatcher bug
        /// (or a header whose size field lies about the delivered byte count,
        /// fatal `oversized` per conventions 2.1) must surface as an error here,
        /// not as a silently mis-decoded message.
        ///
        /// `fd` may be any type that owns a descriptor. It is converted only
        /// once the whole frame has been accepted, so on every error the
        /// caller's own type is what gets dropped: a receiver that must not
        /// close a peer's descriptor in place can say so with its type.
        pub fn decode(
            bytes: &[u8],
            fd: Option<impl Into<std::os::fd::OwnedFd>>,
        ) -> Result<(u32, Self), crate::error::DecodeError> {
            if fd.is_some() != Self::HAS_FD {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: fd.is_some() as u8,
                });
            }
            let header = crate::wire::FrameHeader::decode(bytes)?;
            if header.opcode != Self::OPCODE {
                return Err(crate::error::DecodeError::OpcodeMismatch {
                    expected: Self::OPCODE,
                    actual: header.opcode,
                });
            }
            if header.size as usize != bytes.len() {
                return Err(crate::error::DecodeError::SizeMismatch {
                    declared: header.size,
                    actual: bytes.len(),
                });
            }
            if header.fd_count != Self::HAS_FD as u8 {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: header.fd_count,
                });
            }
            #[allow(unused_mut)]
            let mut pos = crate::wire::HEADER_LEN;
            let mime = crate::wire::read_string(bytes, &mut pos, 32)?;
            let data = crate::wire::read_string(bytes, &mut pos, 61440)?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((header.object_id, OfferSelection { mime, data }))
        }
    }

    /// Event `pointer_constraint_state` (opcode 3) on `vitrin_shim_session`.
    ///
    /// the core's verdict on a pointer_constraint, and its running state
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct PointerConstraintState {
        /// the serial of the pointer_constraint ask this concerns
        pub serial: u32,
        /// what the core did with that ask, and what is in force now
        pub state: crate::generated::vitrin_shim_session::PointerConstraintStatus,
    }

    impl PointerConstraintState {
        pub const OPCODE: u8 = 3;
        pub const HAS_FD: bool = false;
        /// First protocol version at which this message is defined (`message/@since`);
        /// this opcode is not defined on a connection whose negotiated version is
        /// lower, where using it is fatal `invalid_opcode`.
        pub const SINCE: u32 = 2;

        /// Encode into a complete frame (header + argument payload). The fd
        /// argument, if this message has one, is not written here -- send it
        /// out-of-band via `SCM_RIGHTS` alongside these bytes.
        pub fn encode(&self, object_id: u32) -> Vec<u8> {
            let mut out = Vec::new();
            crate::wire::FrameHeader {
                object_id,
                size: 0,
                opcode: Self::OPCODE,
                fd_count: Self::HAS_FD as u8,
            }
            .encode_with_placeholder_size(&mut out);
            crate::wire::write_uint(&mut out, self.serial);
            crate::wire::write_uint(&mut out, self.state.to_wire());
            crate::wire::patch_size(&mut out);
            out
        }

        /// Decode a complete frame (header + argument payload) plus, iff
        /// `Self::HAS_FD`, the fd received alongside it out-of-band. Returns the
        /// frame's `object_id` (routing data the caller's dispatcher needs)
        /// alongside the decoded message.
        ///
        /// `docs/protocol/00-conventions.md` 2.4/5.2 define `fd_violation` as two
        /// independent disjuncts, both checked here: the header's own `fd_count`
        /// byte disagreeing with this message's signature, and the out-of-band
        /// `fd` parameter disagreeing with it. A hostile or buggy peer can make
        /// either one lie without the other, so neither check substitutes for
        /// the other.
        ///
        /// The header's `opcode` and `size` fields are validated in the same
        /// defense-in-depth spirit: the dispatcher already selected this message
        /// type by opcode and delimited the frame by size, but a dispatcher bug
        /// (or a header whose size field lies about the delivered byte count,
        /// fatal `oversized` per conventions 2.1) must surface as an error here,
        /// not as a silently mis-decoded message.
        ///
        /// `fd` may be any type that owns a descriptor. It is converted only
        /// once the whole frame has been accepted, so on every error the
        /// caller's own type is what gets dropped: a receiver that must not
        /// close a peer's descriptor in place can say so with its type.
        pub fn decode(
            bytes: &[u8],
            fd: Option<impl Into<std::os::fd::OwnedFd>>,
        ) -> Result<(u32, Self), crate::error::DecodeError> {
            if fd.is_some() != Self::HAS_FD {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: fd.is_some() as u8,
                });
            }
            let header = crate::wire::FrameHeader::decode(bytes)?;
            if header.opcode != Self::OPCODE {
                return Err(crate::error::DecodeError::OpcodeMismatch {
                    expected: Self::OPCODE,
                    actual: header.opcode,
                });
            }
            if header.size as usize != bytes.len() {
                return Err(crate::error::DecodeError::SizeMismatch {
                    declared: header.size,
                    actual: bytes.len(),
                });
            }
            if header.fd_count != Self::HAS_FD as u8 {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: header.fd_count,
                });
            }
            #[allow(unused_mut)]
            let mut pos = crate::wire::HEADER_LEN;
            let serial = crate::wire::read_uint(bytes, &mut pos)?;
            let state = crate::generated::vitrin_shim_session::PointerConstraintStatus::from_wire(
                crate::wire::read_uint(bytes, &mut pos)?,
            )?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((header.object_id, PointerConstraintState { serial, state }))
        }
    }

    /// Event `designation` (opcode 4) on `vitrin_shim_session`.
    ///
    /// hand this realm one designated file descriptor
    #[derive(Debug)]
    pub struct Designation {
        /// the designated file or directory descriptor; ownership transfers to the receiver, which MUST close it (not present in the byte buffer; carried out-of-band via SCM_RIGHTS)
        pub fd: std::os::fd::OwnedFd,
        /// the core's opaque id for this designation, matching the journal record and the asking agent's designated event
        pub designation_id: u32,
        /// whether the descriptor is a file or a directory subtree
        pub kind: crate::generated::vitrin_powerbox::Kind,
        /// the EFFECTIVE access the human approved, which may be narrower than what was asked
        pub mode: crate::generated::vitrin_powerbox::Mode,
        /// basename of what the human chose, for display only - never a path (max 255 bytes)
        pub name: String,
    }

    impl Designation {
        pub const OPCODE: u8 = 4;
        pub const HAS_FD: bool = true;
        /// First protocol version at which this message is defined (`message/@since`);
        /// this opcode is not defined on a connection whose negotiated version is
        /// lower, where using it is fatal `invalid_opcode`.
        pub const SINCE: u32 = 2;

        /// Encode into a complete frame (header + argument payload). The fd
        /// argument, if this message has one, is not written here -- send it
        /// out-of-band via `SCM_RIGHTS` alongside these bytes.
        pub fn encode(&self, object_id: u32) -> Vec<u8> {
            let mut out = Vec::new();
            crate::wire::FrameHeader {
                object_id,
                size: 0,
                opcode: Self::OPCODE,
                fd_count: Self::HAS_FD as u8,
            }
            .encode_with_placeholder_size(&mut out);
            crate::wire::write_uint(&mut out, self.designation_id);
            crate::wire::write_uint(&mut out, self.kind.to_wire());
            crate::wire::write_uint(&mut out, self.mode.to_wire());
            crate::wire::write_string(&mut out, &self.name, 255);
            crate::wire::patch_size(&mut out);
            out
        }

        /// Decode a complete frame (header + argument payload) plus, iff
        /// `Self::HAS_FD`, the fd received alongside it out-of-band. Returns the
        /// frame's `object_id` (routing data the caller's dispatcher needs)
        /// alongside the decoded message.
        ///
        /// `docs/protocol/00-conventions.md` 2.4/5.2 define `fd_violation` as two
        /// independent disjuncts, both checked here: the header's own `fd_count`
        /// byte disagreeing with this message's signature, and the out-of-band
        /// `fd` parameter disagreeing with it. A hostile or buggy peer can make
        /// either one lie without the other, so neither check substitutes for
        /// the other.
        ///
        /// The header's `opcode` and `size` fields are validated in the same
        /// defense-in-depth spirit: the dispatcher already selected this message
        /// type by opcode and delimited the frame by size, but a dispatcher bug
        /// (or a header whose size field lies about the delivered byte count,
        /// fatal `oversized` per conventions 2.1) must surface as an error here,
        /// not as a silently mis-decoded message.
        ///
        /// `fd` may be any type that owns a descriptor. It is converted only
        /// once the whole frame has been accepted, so on every error the
        /// caller's own type is what gets dropped: a receiver that must not
        /// close a peer's descriptor in place can say so with its type.
        pub fn decode(
            bytes: &[u8],
            fd: Option<impl Into<std::os::fd::OwnedFd>>,
        ) -> Result<(u32, Self), crate::error::DecodeError> {
            if fd.is_some() != Self::HAS_FD {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: fd.is_some() as u8,
                });
            }
            let header = crate::wire::FrameHeader::decode(bytes)?;
            if header.opcode != Self::OPCODE {
                return Err(crate::error::DecodeError::OpcodeMismatch {
                    expected: Self::OPCODE,
                    actual: header.opcode,
                });
            }
            if header.size as usize != bytes.len() {
                return Err(crate::error::DecodeError::SizeMismatch {
                    declared: header.size,
                    actual: bytes.len(),
                });
            }
            if header.fd_count != Self::HAS_FD as u8 {
                return Err(crate::error::DecodeError::FdCountMismatch {
                    expected: Self::HAS_FD as u8,
                    actual: header.fd_count,
                });
            }
            #[allow(unused_mut)]
            let mut pos = crate::wire::HEADER_LEN;
            let fd = fd.expect("fd presence already validated above");
            let designation_id = crate::wire::read_uint(bytes, &mut pos)?;
            let kind = crate::generated::vitrin_powerbox::Kind::from_wire(crate::wire::read_uint(
                bytes, &mut pos,
            )?)?;
            let mode = crate::generated::vitrin_powerbox::Mode::from_wire(crate::wire::read_uint(
                bytes, &mut pos,
            )?)?;
            let name = crate::wire::read_string(bytes, &mut pos, 255)?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((
                header.object_id,
                Designation {
                    fd: fd.into(),
                    designation_id,
                    kind,
                    mode,
                    name,
                },
            ))
        }
    }
}

/// Enum `selection_status` on `vitrin_shim_session`.
///
/// why a selection answer carries no data
///
/// Plain enum: a wire value MUST exactly equal one defined entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum SelectionStatus {
    /// mime and data carry the app's selection
    Ok = 0,
    /// the app has no selection at all
    Empty = 1,
    /// the selection is not well-formed text/plain;charset=utf-8
    WrongType = 2,
    /// the selection exceeds data's byte bound
    TooLarge = 3,
}

impl SelectionStatus {
    /// Every defined entry, in document order. Lets generic code (property
    /// tests, a future C backend) enumerate valid values without hardcoding
    /// them, so an appended entry can never be silently missed.
    pub const ALL: &'static [SelectionStatus] = &[
        SelectionStatus::Ok,
        SelectionStatus::Empty,
        SelectionStatus::WrongType,
        SelectionStatus::TooLarge,
    ];

    /// Decode a wire value, by whole-value membership in the defined entries.
    pub fn from_wire(value: u32) -> Result<Self, crate::error::DecodeError> {
        match value {
            0 => Ok(SelectionStatus::Ok),
            1 => Ok(SelectionStatus::Empty),
            2 => Ok(SelectionStatus::WrongType),
            3 => Ok(SelectionStatus::TooLarge),
            _ => Err(crate::error::DecodeError::InvalidEnumValue {
                interface: "vitrin_shim_session",
                enum_name: "selection_status",
                value,
            }),
        }
    }

    /// The wire value for this entry.
    pub fn to_wire(self) -> u32 {
        self as u32
    }
}

/// Enum `pointer_constraint_kind` on `vitrin_shim_session`.
///
/// what a pointer_constraint asks for, including nothing
///
/// Plain enum: a wire value MUST exactly equal one defined entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum PointerConstraintKind {
    /// withdraw this connection's constraint; surface MUST be null
    None = 0,
    /// pin the pointer; movement reaches the app as relative_motion only
    Lock = 1,
    /// keep the pointer inside the region; absolute motion continues within it
    Confine = 2,
}

impl PointerConstraintKind {
    /// Every defined entry, in document order. Lets generic code (property
    /// tests, a future C backend) enumerate valid values without hardcoding
    /// them, so an appended entry can never be silently missed.
    pub const ALL: &'static [PointerConstraintKind] = &[
        PointerConstraintKind::None,
        PointerConstraintKind::Lock,
        PointerConstraintKind::Confine,
    ];

    /// Decode a wire value, by whole-value membership in the defined entries.
    pub fn from_wire(value: u32) -> Result<Self, crate::error::DecodeError> {
        match value {
            0 => Ok(PointerConstraintKind::None),
            1 => Ok(PointerConstraintKind::Lock),
            2 => Ok(PointerConstraintKind::Confine),
            _ => Err(crate::error::DecodeError::InvalidEnumValue {
                interface: "vitrin_shim_session",
                enum_name: "pointer_constraint_kind",
                value,
            }),
        }
    }

    /// The wire value for this entry.
    pub fn to_wire(self) -> u32 {
        self as u32
    }
}

/// Enum `pointer_constraint_lifetime` on `vitrin_shim_session`.
///
/// whether a constraint survives its own deactivation
///
/// Plain enum: a wire value MUST exactly equal one defined entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum PointerConstraintLifetime {
    /// ends for good at its first deactivation
    Oneshot = 0,
    /// may deactivate and reactivate with no new ask
    Persistent = 1,
}

impl PointerConstraintLifetime {
    /// Every defined entry, in document order. Lets generic code (property
    /// tests, a future C backend) enumerate valid values without hardcoding
    /// them, so an appended entry can never be silently missed.
    pub const ALL: &'static [PointerConstraintLifetime] = &[
        PointerConstraintLifetime::Oneshot,
        PointerConstraintLifetime::Persistent,
    ];

    /// Decode a wire value, by whole-value membership in the defined entries.
    pub fn from_wire(value: u32) -> Result<Self, crate::error::DecodeError> {
        match value {
            0 => Ok(PointerConstraintLifetime::Oneshot),
            1 => Ok(PointerConstraintLifetime::Persistent),
            _ => Err(crate::error::DecodeError::InvalidEnumValue {
                interface: "vitrin_shim_session",
                enum_name: "pointer_constraint_lifetime",
                value,
            }),
        }
    }

    /// The wire value for this entry.
    pub fn to_wire(self) -> u32 {
        self as u32
    }
}

/// Enum `pointer_constraint_status` on `vitrin_shim_session`.
///
/// what the core did with a pointer_constraint, and what is in force
///
/// Plain enum: a wire value MUST exactly equal one defined entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum PointerConstraintStatus {
    /// recorded but not in force; may become active later with no new ask
    Inactive = 0,
    /// in force: absolute motion stops, relative_motion continues, the core hides its own cursor sprite
    Active = 1,
    /// the record is gone: the shim withdrew it, or what it named went away
    Withdrawn = 2,
    /// not recorded at all; the app's object stays inert and this serial is not re-asked
    Refused = 3,
    /// a later ask on this connection replaced it; this serial gets nothing further
    Superseded = 4,
}

impl PointerConstraintStatus {
    /// Every defined entry, in document order. Lets generic code (property
    /// tests, a future C backend) enumerate valid values without hardcoding
    /// them, so an appended entry can never be silently missed.
    pub const ALL: &'static [PointerConstraintStatus] = &[
        PointerConstraintStatus::Inactive,
        PointerConstraintStatus::Active,
        PointerConstraintStatus::Withdrawn,
        PointerConstraintStatus::Refused,
        PointerConstraintStatus::Superseded,
    ];

    /// Decode a wire value, by whole-value membership in the defined entries.
    pub fn from_wire(value: u32) -> Result<Self, crate::error::DecodeError> {
        match value {
            0 => Ok(PointerConstraintStatus::Inactive),
            1 => Ok(PointerConstraintStatus::Active),
            2 => Ok(PointerConstraintStatus::Withdrawn),
            3 => Ok(PointerConstraintStatus::Refused),
            4 => Ok(PointerConstraintStatus::Superseded),
            _ => Err(crate::error::DecodeError::InvalidEnumValue {
                interface: "vitrin_shim_session",
                enum_name: "pointer_constraint_status",
                value,
            }),
        }
    }

    /// The wire value for this entry.
    pub fn to_wire(self) -> u32 {
        self as u32
    }
}

/// Enum `idle_inhibit_state` on `vitrin_shim_session`.
///
/// whether a realm is holding an idle inhibit
///
/// Plain enum: a wire value MUST exactly equal one defined entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum IdleInhibitState {
    /// this realm holds no inhibit; surface MUST be null
    Released = 0,
    /// this realm asks that the screen not blank while its output is on the panel
    Held = 1,
}

impl IdleInhibitState {
    /// Every defined entry, in document order. Lets generic code (property
    /// tests, a future C backend) enumerate valid values without hardcoding
    /// them, so an appended entry can never be silently missed.
    pub const ALL: &'static [IdleInhibitState] =
        &[IdleInhibitState::Released, IdleInhibitState::Held];

    /// Decode a wire value, by whole-value membership in the defined entries.
    pub fn from_wire(value: u32) -> Result<Self, crate::error::DecodeError> {
        match value {
            0 => Ok(IdleInhibitState::Released),
            1 => Ok(IdleInhibitState::Held),
            _ => Err(crate::error::DecodeError::InvalidEnumValue {
                interface: "vitrin_shim_session",
                enum_name: "idle_inhibit_state",
                value,
            }),
        }
    }

    /// The wire value for this entry.
    pub fn to_wire(self) -> u32 {
        self as u32
    }
}
