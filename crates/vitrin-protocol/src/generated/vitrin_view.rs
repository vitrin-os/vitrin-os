// SPDX-License-Identifier: Apache-2.0
//
// GENERATED FILE -- DO NOT EDIT BY HAND.
//
// Source: protocol/vitrin-v0.xml
// Regenerate with: cargo xtask codegen

//! Interface `vitrin_view`, version 2.
//!
//! observation facet (poll-model capture)

pub const INTERFACE_NAME: &str = "vitrin_view";
pub const INTERFACE_VERSION: u32 = 2;

/// Every request on this interface exercises the grant verb `observe`.
pub const VERB: &str = "observe";

pub mod requests {

    /// Request `capture_frame` (opcode 0) on `vitrin_view`.
    ///
    /// request one frame of the realm view
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct CaptureFrame {}

    impl CaptureFrame {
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
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((header.object_id, CaptureFrame {}))
        }
    }

    /// Request `observe_tree` (opcode 1) on `vitrin_view`.
    ///
    /// request the view's semantic tree
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ObserveTree {
        /// the tree version this observer holds, or 0 for none
        pub since_version: u32,
        /// observe_options bits; undefined bits MUST be zero
        pub options: crate::generated::vitrin_view::ObserveOptions,
    }

    impl ObserveTree {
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
            crate::wire::write_uint(&mut out, self.since_version);
            crate::wire::write_uint(&mut out, self.options.bits());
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
            let since_version = crate::wire::read_uint(bytes, &mut pos)?;
            let options = crate::generated::vitrin_view::ObserveOptions::from_bits(
                crate::wire::read_uint(bytes, &mut pos)?,
            )?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((
                header.object_id,
                ObserveTree {
                    since_version,
                    options,
                },
            ))
        }
    }

    /// Request `request_rows` (opcode 2) on `vitrin_view`.
    ///
    /// ask the app for a range of a list's rows, drawn or not
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct RequestRows {
        /// echoed in rows_ready or rows_unavailable
        pub cookie: u32,
        /// core-owned id of the list, table or tree, as observe_tree serves it; nonzero
        pub node_id: u32,
        /// position_in_set of the first row asked for, from 0
        pub first: u32,
        /// how many rows are asked for, 1 to 4096
        pub count: u32,
    }

    impl RequestRows {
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
            crate::wire::write_uint(&mut out, self.cookie);
            crate::wire::write_uint(&mut out, self.node_id);
            crate::wire::write_uint(&mut out, self.first);
            crate::wire::write_uint(&mut out, self.count);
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
            let cookie = crate::wire::read_uint(bytes, &mut pos)?;
            let node_id = crate::wire::read_uint(bytes, &mut pos)?;
            let first = crate::wire::read_uint(bytes, &mut pos)?;
            let count = crate::wire::read_uint(bytes, &mut pos)?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((
                header.object_id,
                RequestRows {
                    cookie,
                    node_id,
                    first,
                    count,
                },
            ))
        }
    }
}

pub mod events {

    /// Event `frame_ready` (opcode 0) on `vitrin_view`.
    ///
    /// one captured frame
    #[derive(Debug)]
    pub struct FrameReady {
        /// fresh memfd holding the frame; ownership transfers to the receiver (not present in the byte buffer; carried out-of-band via SCM_RIGHTS)
        pub fd: std::os::fd::OwnedFd,
        /// pixel format (DRM fourcc value)
        pub format: crate::generated::vitrin_view::Format,
        /// frame width in pixels
        pub width: u32,
        /// frame height in pixels
        pub height: u32,
        /// row stride in bytes; equals width * 4 in version 1
        pub stride: u32,
        /// frame flags; always 0 in version 1
        pub flags: crate::generated::vitrin_view::FrameFlags,
    }

    impl FrameReady {
        pub const OPCODE: u8 = 0;
        pub const HAS_FD: bool = true;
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
            crate::wire::write_uint(&mut out, self.format.to_wire());
            crate::wire::write_uint(&mut out, self.width);
            crate::wire::write_uint(&mut out, self.height);
            crate::wire::write_uint(&mut out, self.stride);
            crate::wire::write_uint(&mut out, self.flags.bits());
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
            let format = crate::generated::vitrin_view::Format::from_wire(crate::wire::read_uint(
                bytes, &mut pos,
            )?)?;
            let width = crate::wire::read_uint(bytes, &mut pos)?;
            let height = crate::wire::read_uint(bytes, &mut pos)?;
            let stride = crate::wire::read_uint(bytes, &mut pos)?;
            let flags = crate::generated::vitrin_view::FrameFlags::from_bits(
                crate::wire::read_uint(bytes, &mut pos)?,
            )?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((
                header.object_id,
                FrameReady {
                    fd: fd.into(),
                    format,
                    width,
                    height,
                    stride,
                    flags,
                },
            ))
        }
    }

    /// Event `tree_ready` (opcode 1) on `vitrin_view`.
    ///
    /// one semantic tree of the view, in a fresh sealed memfd
    #[derive(Debug)]
    pub struct TreeReady {
        /// fresh sealed memfd holding the tree payload; ownership transfers to the receiver (not present in the byte buffer; carried out-of-band via SCM_RIGHTS)
        pub fd: std::os::fd::OwnedFd,
        /// payload length in bytes
        pub size: u32,
        /// the view's epoch value at which this tree was current; 0 for no tree stored
        pub version: u32,
        /// how to read the payload: a full tree or a delta, and whether it carries synthetic nodes
        pub flags: crate::generated::vitrin_view::TreeFlags,
    }

    impl TreeReady {
        pub const OPCODE: u8 = 1;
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
            crate::wire::write_uint(&mut out, self.size);
            crate::wire::write_uint(&mut out, self.version);
            crate::wire::write_uint(&mut out, self.flags.bits());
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
            let size = crate::wire::read_uint(bytes, &mut pos)?;
            let version = crate::wire::read_uint(bytes, &mut pos)?;
            let flags = crate::generated::vitrin_view::TreeFlags::from_bits(
                crate::wire::read_uint(bytes, &mut pos)?,
            )?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((
                header.object_id,
                TreeReady {
                    fd: fd.into(),
                    size,
                    version,
                    flags,
                },
            ))
        }
    }

    /// Event `rows_ready` (opcode 2) on `vitrin_view`.
    ///
    /// rows an app handed over, in a fresh sealed memfd
    #[derive(Debug)]
    pub struct RowsReady {
        /// the request_rows this answers
        pub cookie: u32,
        /// fresh sealed memfd holding the rows' payload; ownership transfers to the receiver (not present in the byte buffer; carried out-of-band via SCM_RIGHTS)
        pub fd: std::os::fd::OwnedFd,
        /// payload length in bytes
        pub size: u32,
        /// the view's epoch value when the server took the app's answer
        pub version: u32,
    }

    impl RowsReady {
        pub const OPCODE: u8 = 2;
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
            crate::wire::write_uint(&mut out, self.cookie);
            crate::wire::write_uint(&mut out, self.size);
            crate::wire::write_uint(&mut out, self.version);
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
            let cookie = crate::wire::read_uint(bytes, &mut pos)?;
            let fd = fd.expect("fd presence already validated above");
            let size = crate::wire::read_uint(bytes, &mut pos)?;
            let version = crate::wire::read_uint(bytes, &mut pos)?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((
                header.object_id,
                RowsReady {
                    cookie,
                    fd: fd.into(),
                    size,
                    version,
                },
            ))
        }
    }

    /// Event `rows_unavailable` (opcode 3) on `vitrin_view`.
    ///
    /// an admitted request_rows that brought no rows
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct RowsUnavailable {
        /// the request_rows this answers
        pub cookie: u32,
        /// why there are no rows
        pub reason: crate::generated::vitrin_view::RowsFailure,
    }

    impl RowsUnavailable {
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
            crate::wire::write_uint(&mut out, self.cookie);
            crate::wire::write_uint(&mut out, self.reason.to_wire());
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
            let cookie = crate::wire::read_uint(bytes, &mut pos)?;
            let reason = crate::generated::vitrin_view::RowsFailure::from_wire(
                crate::wire::read_uint(bytes, &mut pos)?,
            )?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((header.object_id, RowsUnavailable { cookie, reason }))
        }
    }
}

/// Enum `format` on `vitrin_view`.
///
/// pixel formats (DRM fourcc values)
///
/// Plain enum: a wire value MUST exactly equal one defined entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum Format {
    /// 32-bit xRGB, DRM_FORMAT_XRGB8888
    Xrgb8888 = 0x34325258,
    /// 32-bit ARGB, DRM_FORMAT_ARGB8888
    Argb8888 = 0x34325241,
}

impl Format {
    /// Every defined entry, in document order. Lets generic code (property
    /// tests, a future C backend) enumerate valid values without hardcoding
    /// them, so an appended entry can never be silently missed.
    pub const ALL: &'static [Format] = &[Format::Xrgb8888, Format::Argb8888];

    /// Decode a wire value, by whole-value membership in the defined entries.
    pub fn from_wire(value: u32) -> Result<Self, crate::error::DecodeError> {
        match value {
            0x34325258 => Ok(Format::Xrgb8888),
            0x34325241 => Ok(Format::Argb8888),
            _ => Err(crate::error::DecodeError::InvalidEnumValue {
                interface: "vitrin_view",
                enum_name: "format",
                value,
            }),
        }
    }

    /// The wire value for this entry.
    pub fn to_wire(self) -> u32 {
        self as u32
    }
}

/// Enum `frame_flags` on `vitrin_view` (bitfield).
///
/// frame flags (reserved in version 1)
///
/// Bitfield: any combination of the defined entries' bits is a legal wire
/// value; a bit outside their union is invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FrameFlags(u32);

impl FrameFlags {
    /// rows are bottom-up (reserved; never set in version 1)
    pub const Y_INVERT: FrameFlags = FrameFlags(1);
    /// fd is a dmabuf, not a memfd (reserved; never set in version 1)
    pub const DMABUF: FrameFlags = FrameFlags(2);

    /// Union of every defined entry's bits; a wire value with any other
    /// bit set is invalid.
    pub const VALID_MASK: u32 = 1 | 2;

    /// Every defined entry as `(wire name, bit value)`, in IDL document
    /// order. `VALID_MASK` is the union of the values here; this constant
    /// adds the *names*, so a partition of the bitfield (served vs.
    /// unserved, facet-bearing vs. facetless) can be derived by name
    /// instead of transcribed into a list a human has to remember to
    /// update.
    pub const ENTRIES: &'static [(&'static str, u32)] = &[("y_invert", 1), ("dmabuf", 2)];

    /// Decode a wire value, rejecting any bit outside `VALID_MASK`.
    pub fn from_bits(value: u32) -> Result<Self, crate::error::DecodeError> {
        if value & !Self::VALID_MASK != 0 {
            Err(crate::error::DecodeError::InvalidBitfieldValue {
                interface: "vitrin_view",
                enum_name: "frame_flags",
                value,
            })
        } else {
            Ok(FrameFlags(value))
        }
    }

    /// The raw wire bitmask.
    pub fn bits(self) -> u32 {
        self.0
    }

    /// Whether every bit set in `other` is also set in `self`.
    pub fn contains(self, other: FrameFlags) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for FrameFlags {
    type Output = FrameFlags;

    fn bitor(self, rhs: FrameFlags) -> FrameFlags {
        FrameFlags(self.0 | rhs.0)
    }
}

/// Enum `tree_format` on `vitrin_view`.
///
/// the serialization a tree payload is in
///
/// Plain enum: a wire value MUST exactly equal one defined entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum TreeFormat {
    /// the canonical length-prefixed serialization, version 1
    CanonicalV1 = 1,
}

impl TreeFormat {
    /// Every defined entry, in document order. Lets generic code (property
    /// tests, a future C backend) enumerate valid values without hardcoding
    /// them, so an appended entry can never be silently missed.
    pub const ALL: &'static [TreeFormat] = &[TreeFormat::CanonicalV1];

    /// Decode a wire value, by whole-value membership in the defined entries.
    pub fn from_wire(value: u32) -> Result<Self, crate::error::DecodeError> {
        match value {
            1 => Ok(TreeFormat::CanonicalV1),
            _ => Err(crate::error::DecodeError::InvalidEnumValue {
                interface: "vitrin_view",
                enum_name: "tree_format",
                value,
            }),
        }
    }

    /// The wire value for this entry.
    pub fn to_wire(self) -> u32 {
        self as u32
    }
}

/// Enum `tree_flags` on `vitrin_view` (bitfield).
///
/// how to read a tree_ready payload
///
/// Bitfield: any combination of the defined entries' bits is a legal wire
/// value; a bit outside their union is invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct TreeFlags(u32);

impl TreeFlags {
    /// the payload is a delta against observe_tree.since_version (magic VTRD), not a full tree (magic VTRE)
    pub const DELTA: TreeFlags = TreeFlags(1);
    /// reserved for E2.4: the tree carries nodes inferred from pixels (node_state synthetic)
    pub const SYNTHETIC: TreeFlags = TreeFlags(2);

    /// Union of every defined entry's bits; a wire value with any other
    /// bit set is invalid.
    pub const VALID_MASK: u32 = 1 | 2;

    /// Every defined entry as `(wire name, bit value)`, in IDL document
    /// order. `VALID_MASK` is the union of the values here; this constant
    /// adds the *names*, so a partition of the bitfield (served vs.
    /// unserved, facet-bearing vs. facetless) can be derived by name
    /// instead of transcribed into a list a human has to remember to
    /// update.
    pub const ENTRIES: &'static [(&'static str, u32)] = &[("delta", 1), ("synthetic", 2)];

    /// Decode a wire value, rejecting any bit outside `VALID_MASK`.
    pub fn from_bits(value: u32) -> Result<Self, crate::error::DecodeError> {
        if value & !Self::VALID_MASK != 0 {
            Err(crate::error::DecodeError::InvalidBitfieldValue {
                interface: "vitrin_view",
                enum_name: "tree_flags",
                value,
            })
        } else {
            Ok(TreeFlags(value))
        }
    }

    /// The raw wire bitmask.
    pub fn bits(self) -> u32 {
        self.0
    }

    /// Whether every bit set in `other` is also set in `self`.
    pub fn contains(self, other: TreeFlags) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for TreeFlags {
    type Output = TreeFlags;

    fn bitor(self, rhs: TreeFlags) -> TreeFlags {
        TreeFlags(self.0 | rhs.0)
    }
}

/// Enum `observe_options` on `vitrin_view` (bitfield).
///
/// what an observer asks of observe_tree
///
/// Bitfield: any combination of the defined entries' bits is a legal wire
/// value; a bit outside their union is invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ObserveOptions(u32);

impl ObserveOptions {
    /// reserved for E2.4: the observer accepts synthetic nodes in the reply
    pub const ACCEPT_SYNTHETIC: ObserveOptions = ObserveOptions(1);

    /// Union of every defined entry's bits; a wire value with any other
    /// bit set is invalid.
    pub const VALID_MASK: u32 = 1;

    /// Every defined entry as `(wire name, bit value)`, in IDL document
    /// order. `VALID_MASK` is the union of the values here; this constant
    /// adds the *names*, so a partition of the bitfield (served vs.
    /// unserved, facet-bearing vs. facetless) can be derived by name
    /// instead of transcribed into a list a human has to remember to
    /// update.
    pub const ENTRIES: &'static [(&'static str, u32)] = &[("accept_synthetic", 1)];

    /// Decode a wire value, rejecting any bit outside `VALID_MASK`.
    pub fn from_bits(value: u32) -> Result<Self, crate::error::DecodeError> {
        if value & !Self::VALID_MASK != 0 {
            Err(crate::error::DecodeError::InvalidBitfieldValue {
                interface: "vitrin_view",
                enum_name: "observe_options",
                value,
            })
        } else {
            Ok(ObserveOptions(value))
        }
    }

    /// The raw wire bitmask.
    pub fn bits(self) -> u32 {
        self.0
    }

    /// Whether every bit set in `other` is also set in `self`.
    pub fn contains(self, other: ObserveOptions) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for ObserveOptions {
    type Output = ObserveOptions;

    fn bitor(self, rhs: ObserveOptions) -> ObserveOptions {
        ObserveOptions(self.0 | rhs.0)
    }
}

/// Enum `rows_failure` on `vitrin_view`.
///
/// why an admitted request_rows brought no rows
///
/// Plain enum: a wire value MUST exactly equal one defined entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum RowsFailure {
    /// the app does not hand over the rows of this node, or of any: read the list another way
    NotOffered = 1,
    /// the app did not answer in time, or still owes an answer that ran out
    TimedOut = 2,
    /// too many request_rows of this connection or on this view are unanswered; ask again when one is
    Busy = 3,
    /// the node is not in the view's tree, or left it (or the view lost its surface) while the app was asked
    Gone = 4,
    /// this server failed while it carried the admitted use out; neither the grant nor the app is at fault
    Internal = 5,
}

impl RowsFailure {
    /// Every defined entry, in document order. Lets generic code (property
    /// tests, a future C backend) enumerate valid values without hardcoding
    /// them, so an appended entry can never be silently missed.
    pub const ALL: &'static [RowsFailure] = &[
        RowsFailure::NotOffered,
        RowsFailure::TimedOut,
        RowsFailure::Busy,
        RowsFailure::Gone,
        RowsFailure::Internal,
    ];

    /// Decode a wire value, by whole-value membership in the defined entries.
    pub fn from_wire(value: u32) -> Result<Self, crate::error::DecodeError> {
        match value {
            1 => Ok(RowsFailure::NotOffered),
            2 => Ok(RowsFailure::TimedOut),
            3 => Ok(RowsFailure::Busy),
            4 => Ok(RowsFailure::Gone),
            5 => Ok(RowsFailure::Internal),
            _ => Err(crate::error::DecodeError::InvalidEnumValue {
                interface: "vitrin_view",
                enum_name: "rows_failure",
                value,
            }),
        }
    }

    /// The wire value for this entry.
    pub fn to_wire(self) -> u32 {
        self as u32
    }
}

/// Enum `node_role` on `vitrin_view`.
///
/// what a semantic node is: AccessKit's roles, pinned
///
/// Plain enum: a wire value MUST exactly equal one defined entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum NodeRole {
    /// AccessKit Role::Unknown
    Unknown = 0,
    /// AccessKit Role::TextRun
    TextRun = 1,
    /// AccessKit Role::Cell
    Cell = 2,
    /// AccessKit Role::Label
    Label = 3,
    /// AccessKit Role::Image
    Image = 4,
    /// AccessKit Role::Link
    Link = 5,
    /// AccessKit Role::Row
    Row = 6,
    /// AccessKit Role::ListItem
    ListItem = 7,
    /// AccessKit Role::ListMarker
    ListMarker = 8,
    /// AccessKit Role::TreeItem
    TreeItem = 9,
    /// AccessKit Role::ListBoxOption
    ListBoxOption = 10,
    /// AccessKit Role::MenuItem
    MenuItem = 11,
    /// AccessKit Role::MenuListOption
    MenuListOption = 12,
    /// AccessKit Role::Paragraph
    Paragraph = 13,
    /// AccessKit Role::GenericContainer
    GenericContainer = 14,
    /// AccessKit Role::CheckBox
    CheckBox = 15,
    /// AccessKit Role::RadioButton
    RadioButton = 16,
    /// AccessKit Role::TextInput
    TextInput = 17,
    /// AccessKit Role::Button
    Button = 18,
    /// AccessKit Role::DefaultButton
    DefaultButton = 19,
    /// AccessKit Role::Pane
    Pane = 20,
    /// AccessKit Role::RowHeader
    RowHeader = 21,
    /// AccessKit Role::ColumnHeader
    ColumnHeader = 22,
    /// AccessKit Role::RowGroup
    RowGroup = 23,
    /// AccessKit Role::List
    List = 24,
    /// AccessKit Role::Table
    Table = 25,
    /// AccessKit Role::LayoutTableCell
    LayoutTableCell = 26,
    /// AccessKit Role::LayoutTableRow
    LayoutTableRow = 27,
    /// AccessKit Role::LayoutTable
    LayoutTable = 28,
    /// AccessKit Role::Switch
    Switch = 29,
    /// AccessKit Role::Menu
    Menu = 30,
    /// AccessKit Role::MultilineTextInput
    MultilineTextInput = 31,
    /// AccessKit Role::SearchInput
    SearchInput = 32,
    /// AccessKit Role::DateInput
    DateInput = 33,
    /// AccessKit Role::DateTimeInput
    DateTimeInput = 34,
    /// AccessKit Role::WeekInput
    WeekInput = 35,
    /// AccessKit Role::MonthInput
    MonthInput = 36,
    /// AccessKit Role::TimeInput
    TimeInput = 37,
    /// AccessKit Role::EmailInput
    EmailInput = 38,
    /// AccessKit Role::NumberInput
    NumberInput = 39,
    /// AccessKit Role::PasswordInput
    PasswordInput = 40,
    /// AccessKit Role::PhoneNumberInput
    PhoneNumberInput = 41,
    /// AccessKit Role::UrlInput
    UrlInput = 42,
    /// AccessKit Role::Abbr
    Abbr = 43,
    /// AccessKit Role::Alert
    Alert = 44,
    /// AccessKit Role::AlertDialog
    AlertDialog = 45,
    /// AccessKit Role::Application
    Application = 46,
    /// AccessKit Role::Article
    Article = 47,
    /// AccessKit Role::Audio
    Audio = 48,
    /// AccessKit Role::Banner
    Banner = 49,
    /// AccessKit Role::Blockquote
    Blockquote = 50,
    /// AccessKit Role::Canvas
    Canvas = 51,
    /// AccessKit Role::Caption
    Caption = 52,
    /// AccessKit Role::Caret
    Caret = 53,
    /// AccessKit Role::Code
    Code = 54,
    /// AccessKit Role::ColorWell
    ColorWell = 55,
    /// AccessKit Role::ComboBox
    ComboBox = 56,
    /// AccessKit Role::EditableComboBox
    EditableComboBox = 57,
    /// AccessKit Role::Complementary
    Complementary = 58,
    /// AccessKit Role::Comment
    Comment = 59,
    /// AccessKit Role::ContentDeletion
    ContentDeletion = 60,
    /// AccessKit Role::ContentInsertion
    ContentInsertion = 61,
    /// AccessKit Role::ContentInfo
    ContentInfo = 62,
    /// AccessKit Role::Definition
    Definition = 63,
    /// AccessKit Role::DescriptionList
    DescriptionList = 64,
    /// AccessKit Role::Details
    Details = 65,
    /// AccessKit Role::Dialog
    Dialog = 66,
    /// AccessKit Role::DisclosureTriangle
    DisclosureTriangle = 67,
    /// AccessKit Role::Document
    Document = 68,
    /// AccessKit Role::EmbeddedObject
    EmbeddedObject = 69,
    /// AccessKit Role::Emphasis
    Emphasis = 70,
    /// AccessKit Role::Feed
    Feed = 71,
    /// AccessKit Role::FigureCaption
    FigureCaption = 72,
    /// AccessKit Role::Figure
    Figure = 73,
    /// AccessKit Role::Footer
    Footer = 74,
    /// AccessKit Role::Form
    Form = 75,
    /// AccessKit Role::Grid
    Grid = 76,
    /// AccessKit Role::GridCell
    GridCell = 77,
    /// AccessKit Role::Group
    Group = 78,
    /// AccessKit Role::Header
    Header = 79,
    /// AccessKit Role::Heading
    Heading = 80,
    /// AccessKit Role::Iframe
    Iframe = 81,
    /// AccessKit Role::IframePresentational
    IframePresentational = 82,
    /// AccessKit Role::ImeCandidate
    ImeCandidate = 83,
    /// AccessKit Role::Keyboard
    Keyboard = 84,
    /// AccessKit Role::Legend
    Legend = 85,
    /// AccessKit Role::LineBreak
    LineBreak = 86,
    /// AccessKit Role::ListBox
    ListBox = 87,
    /// AccessKit Role::Log
    Log = 88,
    /// AccessKit Role::Main
    Main = 89,
    /// AccessKit Role::Mark
    Mark = 90,
    /// AccessKit Role::Marquee
    Marquee = 91,
    /// AccessKit Role::Math
    Math = 92,
    /// AccessKit Role::MenuBar
    MenuBar = 93,
    /// AccessKit Role::MenuItemCheckBox
    MenuItemCheckBox = 94,
    /// AccessKit Role::MenuItemRadio
    MenuItemRadio = 95,
    /// AccessKit Role::MenuListPopup
    MenuListPopup = 96,
    /// AccessKit Role::Meter
    Meter = 97,
    /// AccessKit Role::Navigation
    Navigation = 98,
    /// AccessKit Role::Note
    Note = 99,
    /// AccessKit Role::PluginObject
    PluginObject = 100,
    /// AccessKit Role::ProgressIndicator
    ProgressIndicator = 101,
    /// AccessKit Role::RadioGroup
    RadioGroup = 102,
    /// AccessKit Role::Region
    Region = 103,
    /// AccessKit Role::RootWebArea
    RootWebArea = 104,
    /// AccessKit Role::Ruby
    Ruby = 105,
    /// AccessKit Role::RubyAnnotation
    RubyAnnotation = 106,
    /// AccessKit Role::ScrollBar
    ScrollBar = 107,
    /// AccessKit Role::ScrollView
    ScrollView = 108,
    /// AccessKit Role::Search
    Search = 109,
    /// AccessKit Role::Section
    Section = 110,
    /// AccessKit Role::SectionFooter
    SectionFooter = 111,
    /// AccessKit Role::SectionHeader
    SectionHeader = 112,
    /// AccessKit Role::Slider
    Slider = 113,
    /// AccessKit Role::SpinButton
    SpinButton = 114,
    /// AccessKit Role::Splitter
    Splitter = 115,
    /// AccessKit Role::Status
    Status = 116,
    /// AccessKit Role::Strong
    Strong = 117,
    /// AccessKit Role::Suggestion
    Suggestion = 118,
    /// AccessKit Role::SvgRoot
    SvgRoot = 119,
    /// AccessKit Role::Tab
    Tab = 120,
    /// AccessKit Role::TabList
    TabList = 121,
    /// AccessKit Role::TabPanel
    TabPanel = 122,
    /// AccessKit Role::Term
    Term = 123,
    /// AccessKit Role::Time
    Time = 124,
    /// AccessKit Role::Timer
    Timer = 125,
    /// AccessKit Role::TitleBar
    TitleBar = 126,
    /// AccessKit Role::Toolbar
    Toolbar = 127,
    /// AccessKit Role::Tooltip
    Tooltip = 128,
    /// AccessKit Role::Tree
    Tree = 129,
    /// AccessKit Role::TreeGrid
    TreeGrid = 130,
    /// AccessKit Role::Video
    Video = 131,
    /// AccessKit Role::WebView
    WebView = 132,
    /// AccessKit Role::Window
    Window = 133,
    /// AccessKit Role::PdfActionableHighlight
    PdfActionableHighlight = 134,
    /// AccessKit Role::PdfRoot
    PdfRoot = 135,
    /// AccessKit Role::GraphicsDocument
    GraphicsDocument = 136,
    /// AccessKit Role::GraphicsObject
    GraphicsObject = 137,
    /// AccessKit Role::GraphicsSymbol
    GraphicsSymbol = 138,
    /// AccessKit Role::DocAbstract
    DocAbstract = 139,
    /// AccessKit Role::DocAcknowledgements
    DocAcknowledgements = 140,
    /// AccessKit Role::DocAfterword
    DocAfterword = 141,
    /// AccessKit Role::DocAppendix
    DocAppendix = 142,
    /// AccessKit Role::DocBackLink
    DocBackLink = 143,
    /// AccessKit Role::DocBiblioEntry
    DocBiblioEntry = 144,
    /// AccessKit Role::DocBibliography
    DocBibliography = 145,
    /// AccessKit Role::DocBiblioRef
    DocBiblioRef = 146,
    /// AccessKit Role::DocChapter
    DocChapter = 147,
    /// AccessKit Role::DocColophon
    DocColophon = 148,
    /// AccessKit Role::DocConclusion
    DocConclusion = 149,
    /// AccessKit Role::DocCover
    DocCover = 150,
    /// AccessKit Role::DocCredit
    DocCredit = 151,
    /// AccessKit Role::DocCredits
    DocCredits = 152,
    /// AccessKit Role::DocDedication
    DocDedication = 153,
    /// AccessKit Role::DocEndnote
    DocEndnote = 154,
    /// AccessKit Role::DocEndnotes
    DocEndnotes = 155,
    /// AccessKit Role::DocEpigraph
    DocEpigraph = 156,
    /// AccessKit Role::DocEpilogue
    DocEpilogue = 157,
    /// AccessKit Role::DocErrata
    DocErrata = 158,
    /// AccessKit Role::DocExample
    DocExample = 159,
    /// AccessKit Role::DocFootnote
    DocFootnote = 160,
    /// AccessKit Role::DocForeword
    DocForeword = 161,
    /// AccessKit Role::DocGlossary
    DocGlossary = 162,
    /// AccessKit Role::DocGlossRef
    DocGlossRef = 163,
    /// AccessKit Role::DocIndex
    DocIndex = 164,
    /// AccessKit Role::DocIntroduction
    DocIntroduction = 165,
    /// AccessKit Role::DocNoteRef
    DocNoteRef = 166,
    /// AccessKit Role::DocNotice
    DocNotice = 167,
    /// AccessKit Role::DocPageBreak
    DocPageBreak = 168,
    /// AccessKit Role::DocPageFooter
    DocPageFooter = 169,
    /// AccessKit Role::DocPageHeader
    DocPageHeader = 170,
    /// AccessKit Role::DocPageList
    DocPageList = 171,
    /// AccessKit Role::DocPart
    DocPart = 172,
    /// AccessKit Role::DocPreface
    DocPreface = 173,
    /// AccessKit Role::DocPrologue
    DocPrologue = 174,
    /// AccessKit Role::DocPullquote
    DocPullquote = 175,
    /// AccessKit Role::DocQna
    DocQna = 176,
    /// AccessKit Role::DocSubtitle
    DocSubtitle = 177,
    /// AccessKit Role::DocTip
    DocTip = 178,
    /// AccessKit Role::DocToc
    DocToc = 179,
    /// AccessKit Role::ListGrid
    ListGrid = 180,
    /// AccessKit Role::Terminal
    Terminal = 181,
}

impl NodeRole {
    /// Every defined entry, in document order. Lets generic code (property
    /// tests, a future C backend) enumerate valid values without hardcoding
    /// them, so an appended entry can never be silently missed.
    pub const ALL: &'static [NodeRole] = &[
        NodeRole::Unknown,
        NodeRole::TextRun,
        NodeRole::Cell,
        NodeRole::Label,
        NodeRole::Image,
        NodeRole::Link,
        NodeRole::Row,
        NodeRole::ListItem,
        NodeRole::ListMarker,
        NodeRole::TreeItem,
        NodeRole::ListBoxOption,
        NodeRole::MenuItem,
        NodeRole::MenuListOption,
        NodeRole::Paragraph,
        NodeRole::GenericContainer,
        NodeRole::CheckBox,
        NodeRole::RadioButton,
        NodeRole::TextInput,
        NodeRole::Button,
        NodeRole::DefaultButton,
        NodeRole::Pane,
        NodeRole::RowHeader,
        NodeRole::ColumnHeader,
        NodeRole::RowGroup,
        NodeRole::List,
        NodeRole::Table,
        NodeRole::LayoutTableCell,
        NodeRole::LayoutTableRow,
        NodeRole::LayoutTable,
        NodeRole::Switch,
        NodeRole::Menu,
        NodeRole::MultilineTextInput,
        NodeRole::SearchInput,
        NodeRole::DateInput,
        NodeRole::DateTimeInput,
        NodeRole::WeekInput,
        NodeRole::MonthInput,
        NodeRole::TimeInput,
        NodeRole::EmailInput,
        NodeRole::NumberInput,
        NodeRole::PasswordInput,
        NodeRole::PhoneNumberInput,
        NodeRole::UrlInput,
        NodeRole::Abbr,
        NodeRole::Alert,
        NodeRole::AlertDialog,
        NodeRole::Application,
        NodeRole::Article,
        NodeRole::Audio,
        NodeRole::Banner,
        NodeRole::Blockquote,
        NodeRole::Canvas,
        NodeRole::Caption,
        NodeRole::Caret,
        NodeRole::Code,
        NodeRole::ColorWell,
        NodeRole::ComboBox,
        NodeRole::EditableComboBox,
        NodeRole::Complementary,
        NodeRole::Comment,
        NodeRole::ContentDeletion,
        NodeRole::ContentInsertion,
        NodeRole::ContentInfo,
        NodeRole::Definition,
        NodeRole::DescriptionList,
        NodeRole::Details,
        NodeRole::Dialog,
        NodeRole::DisclosureTriangle,
        NodeRole::Document,
        NodeRole::EmbeddedObject,
        NodeRole::Emphasis,
        NodeRole::Feed,
        NodeRole::FigureCaption,
        NodeRole::Figure,
        NodeRole::Footer,
        NodeRole::Form,
        NodeRole::Grid,
        NodeRole::GridCell,
        NodeRole::Group,
        NodeRole::Header,
        NodeRole::Heading,
        NodeRole::Iframe,
        NodeRole::IframePresentational,
        NodeRole::ImeCandidate,
        NodeRole::Keyboard,
        NodeRole::Legend,
        NodeRole::LineBreak,
        NodeRole::ListBox,
        NodeRole::Log,
        NodeRole::Main,
        NodeRole::Mark,
        NodeRole::Marquee,
        NodeRole::Math,
        NodeRole::MenuBar,
        NodeRole::MenuItemCheckBox,
        NodeRole::MenuItemRadio,
        NodeRole::MenuListPopup,
        NodeRole::Meter,
        NodeRole::Navigation,
        NodeRole::Note,
        NodeRole::PluginObject,
        NodeRole::ProgressIndicator,
        NodeRole::RadioGroup,
        NodeRole::Region,
        NodeRole::RootWebArea,
        NodeRole::Ruby,
        NodeRole::RubyAnnotation,
        NodeRole::ScrollBar,
        NodeRole::ScrollView,
        NodeRole::Search,
        NodeRole::Section,
        NodeRole::SectionFooter,
        NodeRole::SectionHeader,
        NodeRole::Slider,
        NodeRole::SpinButton,
        NodeRole::Splitter,
        NodeRole::Status,
        NodeRole::Strong,
        NodeRole::Suggestion,
        NodeRole::SvgRoot,
        NodeRole::Tab,
        NodeRole::TabList,
        NodeRole::TabPanel,
        NodeRole::Term,
        NodeRole::Time,
        NodeRole::Timer,
        NodeRole::TitleBar,
        NodeRole::Toolbar,
        NodeRole::Tooltip,
        NodeRole::Tree,
        NodeRole::TreeGrid,
        NodeRole::Video,
        NodeRole::WebView,
        NodeRole::Window,
        NodeRole::PdfActionableHighlight,
        NodeRole::PdfRoot,
        NodeRole::GraphicsDocument,
        NodeRole::GraphicsObject,
        NodeRole::GraphicsSymbol,
        NodeRole::DocAbstract,
        NodeRole::DocAcknowledgements,
        NodeRole::DocAfterword,
        NodeRole::DocAppendix,
        NodeRole::DocBackLink,
        NodeRole::DocBiblioEntry,
        NodeRole::DocBibliography,
        NodeRole::DocBiblioRef,
        NodeRole::DocChapter,
        NodeRole::DocColophon,
        NodeRole::DocConclusion,
        NodeRole::DocCover,
        NodeRole::DocCredit,
        NodeRole::DocCredits,
        NodeRole::DocDedication,
        NodeRole::DocEndnote,
        NodeRole::DocEndnotes,
        NodeRole::DocEpigraph,
        NodeRole::DocEpilogue,
        NodeRole::DocErrata,
        NodeRole::DocExample,
        NodeRole::DocFootnote,
        NodeRole::DocForeword,
        NodeRole::DocGlossary,
        NodeRole::DocGlossRef,
        NodeRole::DocIndex,
        NodeRole::DocIntroduction,
        NodeRole::DocNoteRef,
        NodeRole::DocNotice,
        NodeRole::DocPageBreak,
        NodeRole::DocPageFooter,
        NodeRole::DocPageHeader,
        NodeRole::DocPageList,
        NodeRole::DocPart,
        NodeRole::DocPreface,
        NodeRole::DocPrologue,
        NodeRole::DocPullquote,
        NodeRole::DocQna,
        NodeRole::DocSubtitle,
        NodeRole::DocTip,
        NodeRole::DocToc,
        NodeRole::ListGrid,
        NodeRole::Terminal,
    ];

    /// Decode a wire value, by whole-value membership in the defined entries.
    pub fn from_wire(value: u32) -> Result<Self, crate::error::DecodeError> {
        match value {
            0 => Ok(NodeRole::Unknown),
            1 => Ok(NodeRole::TextRun),
            2 => Ok(NodeRole::Cell),
            3 => Ok(NodeRole::Label),
            4 => Ok(NodeRole::Image),
            5 => Ok(NodeRole::Link),
            6 => Ok(NodeRole::Row),
            7 => Ok(NodeRole::ListItem),
            8 => Ok(NodeRole::ListMarker),
            9 => Ok(NodeRole::TreeItem),
            10 => Ok(NodeRole::ListBoxOption),
            11 => Ok(NodeRole::MenuItem),
            12 => Ok(NodeRole::MenuListOption),
            13 => Ok(NodeRole::Paragraph),
            14 => Ok(NodeRole::GenericContainer),
            15 => Ok(NodeRole::CheckBox),
            16 => Ok(NodeRole::RadioButton),
            17 => Ok(NodeRole::TextInput),
            18 => Ok(NodeRole::Button),
            19 => Ok(NodeRole::DefaultButton),
            20 => Ok(NodeRole::Pane),
            21 => Ok(NodeRole::RowHeader),
            22 => Ok(NodeRole::ColumnHeader),
            23 => Ok(NodeRole::RowGroup),
            24 => Ok(NodeRole::List),
            25 => Ok(NodeRole::Table),
            26 => Ok(NodeRole::LayoutTableCell),
            27 => Ok(NodeRole::LayoutTableRow),
            28 => Ok(NodeRole::LayoutTable),
            29 => Ok(NodeRole::Switch),
            30 => Ok(NodeRole::Menu),
            31 => Ok(NodeRole::MultilineTextInput),
            32 => Ok(NodeRole::SearchInput),
            33 => Ok(NodeRole::DateInput),
            34 => Ok(NodeRole::DateTimeInput),
            35 => Ok(NodeRole::WeekInput),
            36 => Ok(NodeRole::MonthInput),
            37 => Ok(NodeRole::TimeInput),
            38 => Ok(NodeRole::EmailInput),
            39 => Ok(NodeRole::NumberInput),
            40 => Ok(NodeRole::PasswordInput),
            41 => Ok(NodeRole::PhoneNumberInput),
            42 => Ok(NodeRole::UrlInput),
            43 => Ok(NodeRole::Abbr),
            44 => Ok(NodeRole::Alert),
            45 => Ok(NodeRole::AlertDialog),
            46 => Ok(NodeRole::Application),
            47 => Ok(NodeRole::Article),
            48 => Ok(NodeRole::Audio),
            49 => Ok(NodeRole::Banner),
            50 => Ok(NodeRole::Blockquote),
            51 => Ok(NodeRole::Canvas),
            52 => Ok(NodeRole::Caption),
            53 => Ok(NodeRole::Caret),
            54 => Ok(NodeRole::Code),
            55 => Ok(NodeRole::ColorWell),
            56 => Ok(NodeRole::ComboBox),
            57 => Ok(NodeRole::EditableComboBox),
            58 => Ok(NodeRole::Complementary),
            59 => Ok(NodeRole::Comment),
            60 => Ok(NodeRole::ContentDeletion),
            61 => Ok(NodeRole::ContentInsertion),
            62 => Ok(NodeRole::ContentInfo),
            63 => Ok(NodeRole::Definition),
            64 => Ok(NodeRole::DescriptionList),
            65 => Ok(NodeRole::Details),
            66 => Ok(NodeRole::Dialog),
            67 => Ok(NodeRole::DisclosureTriangle),
            68 => Ok(NodeRole::Document),
            69 => Ok(NodeRole::EmbeddedObject),
            70 => Ok(NodeRole::Emphasis),
            71 => Ok(NodeRole::Feed),
            72 => Ok(NodeRole::FigureCaption),
            73 => Ok(NodeRole::Figure),
            74 => Ok(NodeRole::Footer),
            75 => Ok(NodeRole::Form),
            76 => Ok(NodeRole::Grid),
            77 => Ok(NodeRole::GridCell),
            78 => Ok(NodeRole::Group),
            79 => Ok(NodeRole::Header),
            80 => Ok(NodeRole::Heading),
            81 => Ok(NodeRole::Iframe),
            82 => Ok(NodeRole::IframePresentational),
            83 => Ok(NodeRole::ImeCandidate),
            84 => Ok(NodeRole::Keyboard),
            85 => Ok(NodeRole::Legend),
            86 => Ok(NodeRole::LineBreak),
            87 => Ok(NodeRole::ListBox),
            88 => Ok(NodeRole::Log),
            89 => Ok(NodeRole::Main),
            90 => Ok(NodeRole::Mark),
            91 => Ok(NodeRole::Marquee),
            92 => Ok(NodeRole::Math),
            93 => Ok(NodeRole::MenuBar),
            94 => Ok(NodeRole::MenuItemCheckBox),
            95 => Ok(NodeRole::MenuItemRadio),
            96 => Ok(NodeRole::MenuListPopup),
            97 => Ok(NodeRole::Meter),
            98 => Ok(NodeRole::Navigation),
            99 => Ok(NodeRole::Note),
            100 => Ok(NodeRole::PluginObject),
            101 => Ok(NodeRole::ProgressIndicator),
            102 => Ok(NodeRole::RadioGroup),
            103 => Ok(NodeRole::Region),
            104 => Ok(NodeRole::RootWebArea),
            105 => Ok(NodeRole::Ruby),
            106 => Ok(NodeRole::RubyAnnotation),
            107 => Ok(NodeRole::ScrollBar),
            108 => Ok(NodeRole::ScrollView),
            109 => Ok(NodeRole::Search),
            110 => Ok(NodeRole::Section),
            111 => Ok(NodeRole::SectionFooter),
            112 => Ok(NodeRole::SectionHeader),
            113 => Ok(NodeRole::Slider),
            114 => Ok(NodeRole::SpinButton),
            115 => Ok(NodeRole::Splitter),
            116 => Ok(NodeRole::Status),
            117 => Ok(NodeRole::Strong),
            118 => Ok(NodeRole::Suggestion),
            119 => Ok(NodeRole::SvgRoot),
            120 => Ok(NodeRole::Tab),
            121 => Ok(NodeRole::TabList),
            122 => Ok(NodeRole::TabPanel),
            123 => Ok(NodeRole::Term),
            124 => Ok(NodeRole::Time),
            125 => Ok(NodeRole::Timer),
            126 => Ok(NodeRole::TitleBar),
            127 => Ok(NodeRole::Toolbar),
            128 => Ok(NodeRole::Tooltip),
            129 => Ok(NodeRole::Tree),
            130 => Ok(NodeRole::TreeGrid),
            131 => Ok(NodeRole::Video),
            132 => Ok(NodeRole::WebView),
            133 => Ok(NodeRole::Window),
            134 => Ok(NodeRole::PdfActionableHighlight),
            135 => Ok(NodeRole::PdfRoot),
            136 => Ok(NodeRole::GraphicsDocument),
            137 => Ok(NodeRole::GraphicsObject),
            138 => Ok(NodeRole::GraphicsSymbol),
            139 => Ok(NodeRole::DocAbstract),
            140 => Ok(NodeRole::DocAcknowledgements),
            141 => Ok(NodeRole::DocAfterword),
            142 => Ok(NodeRole::DocAppendix),
            143 => Ok(NodeRole::DocBackLink),
            144 => Ok(NodeRole::DocBiblioEntry),
            145 => Ok(NodeRole::DocBibliography),
            146 => Ok(NodeRole::DocBiblioRef),
            147 => Ok(NodeRole::DocChapter),
            148 => Ok(NodeRole::DocColophon),
            149 => Ok(NodeRole::DocConclusion),
            150 => Ok(NodeRole::DocCover),
            151 => Ok(NodeRole::DocCredit),
            152 => Ok(NodeRole::DocCredits),
            153 => Ok(NodeRole::DocDedication),
            154 => Ok(NodeRole::DocEndnote),
            155 => Ok(NodeRole::DocEndnotes),
            156 => Ok(NodeRole::DocEpigraph),
            157 => Ok(NodeRole::DocEpilogue),
            158 => Ok(NodeRole::DocErrata),
            159 => Ok(NodeRole::DocExample),
            160 => Ok(NodeRole::DocFootnote),
            161 => Ok(NodeRole::DocForeword),
            162 => Ok(NodeRole::DocGlossary),
            163 => Ok(NodeRole::DocGlossRef),
            164 => Ok(NodeRole::DocIndex),
            165 => Ok(NodeRole::DocIntroduction),
            166 => Ok(NodeRole::DocNoteRef),
            167 => Ok(NodeRole::DocNotice),
            168 => Ok(NodeRole::DocPageBreak),
            169 => Ok(NodeRole::DocPageFooter),
            170 => Ok(NodeRole::DocPageHeader),
            171 => Ok(NodeRole::DocPageList),
            172 => Ok(NodeRole::DocPart),
            173 => Ok(NodeRole::DocPreface),
            174 => Ok(NodeRole::DocPrologue),
            175 => Ok(NodeRole::DocPullquote),
            176 => Ok(NodeRole::DocQna),
            177 => Ok(NodeRole::DocSubtitle),
            178 => Ok(NodeRole::DocTip),
            179 => Ok(NodeRole::DocToc),
            180 => Ok(NodeRole::ListGrid),
            181 => Ok(NodeRole::Terminal),
            _ => Err(crate::error::DecodeError::InvalidEnumValue {
                interface: "vitrin_view",
                enum_name: "node_role",
                value,
            }),
        }
    }

    /// The wire value for this entry.
    pub fn to_wire(self) -> u32 {
        self as u32
    }
}

/// Enum `node_property` on `vitrin_view`.
///
/// the ids of a semantic node's properties
///
/// Plain enum: a wire value MUST exactly equal one defined entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum NodeProperty {
    /// the node's accessible name (AccessKit label), UTF-8
    Name = 1,
    /// the node's accessible description, UTF-8
    Description = 2,
    /// the node's text value, UTF-8; a text over 4096 bytes is in text_run children instead
    Value = 3,
    /// a row's place among the rows of its list, u32, counted from 0
    PositionInSet = 4,
    /// on a list or tree: how many rows the app says it has, drawn or not, u32
    SizeOfSet = 5,
    /// on a table or tree grid: how many rows the app says it has, drawn or not, u32
    RowCount = 6,
    /// reserved for E2.4: inference confidence of a synthetic node, one byte
    Confidence = 32768,
    /// opaque bytes naming the source node within one shim connection, compared only for equality
    SourceKey = 32769,
    /// how many children of this node the producer left out of the tree, u32, never 0
    ChildrenOmitted = 32770,
}

impl NodeProperty {
    /// Every defined entry, in document order. Lets generic code (property
    /// tests, a future C backend) enumerate valid values without hardcoding
    /// them, so an appended entry can never be silently missed.
    pub const ALL: &'static [NodeProperty] = &[
        NodeProperty::Name,
        NodeProperty::Description,
        NodeProperty::Value,
        NodeProperty::PositionInSet,
        NodeProperty::SizeOfSet,
        NodeProperty::RowCount,
        NodeProperty::Confidence,
        NodeProperty::SourceKey,
        NodeProperty::ChildrenOmitted,
    ];

    /// Decode a wire value, by whole-value membership in the defined entries.
    pub fn from_wire(value: u32) -> Result<Self, crate::error::DecodeError> {
        match value {
            1 => Ok(NodeProperty::Name),
            2 => Ok(NodeProperty::Description),
            3 => Ok(NodeProperty::Value),
            4 => Ok(NodeProperty::PositionInSet),
            5 => Ok(NodeProperty::SizeOfSet),
            6 => Ok(NodeProperty::RowCount),
            32768 => Ok(NodeProperty::Confidence),
            32769 => Ok(NodeProperty::SourceKey),
            32770 => Ok(NodeProperty::ChildrenOmitted),
            _ => Err(crate::error::DecodeError::InvalidEnumValue {
                interface: "vitrin_view",
                enum_name: "node_property",
                value,
            }),
        }
    }

    /// The wire value for this entry.
    pub fn to_wire(self) -> u32 {
        self as u32
    }
}

/// Enum `node_state` on `vitrin_view`.
///
/// what is true of a semantic node: a set of these
///
/// Plain enum: a wire value MUST exactly equal one defined entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum NodeState {
    /// the tree's focused node (AccessKit TreeUpdate::focus)
    Focused = 0,
    /// perceivable but not operable
    Disabled = 1,
    /// its value can be read but not changed
    ReadOnly = 2,
    /// input or selection is required
    Required = 3,
    /// excluded from what assistive technology is shown
    Hidden = 4,
    /// a modal: the rest of the window is inert while it is up
    Modal = 5,
    /// being modified; its subtree may be incomplete
    Busy = 6,
    /// a link that has been visited
    Visited = 7,
    /// more than one descendant may be selected
    Multiselectable = 8,
    /// a toggle control, whatever its current value
    Checkable = 9,
    /// a toggle control that is on (implies checkable)
    Checked = 10,
    /// a toggle control that is partly on (implies checkable)
    Mixed = 11,
    /// can be expanded or collapsed, whatever it is now
    Expandable = 12,
    /// expanded (implies expandable)
    Expanded = 13,
    /// can be selected, whatever it is now
    Selectable = 14,
    /// selected (implies selectable)
    Selected = 15,
    /// its input is invalid
    Invalid = 16,
    /// its input or text has a grammar error
    InvalidGrammar = 17,
    /// its input or text has a spelling error
    InvalidSpelling = 18,
    /// mid-transition, geometry not final; node-addressed actuation on it is answered stale (E2.3)
    InTransition = 32768,
    /// reserved for E2.4: inferred from pixels, not reported by the app
    Synthetic = 32769,
}

impl NodeState {
    /// Every defined entry, in document order. Lets generic code (property
    /// tests, a future C backend) enumerate valid values without hardcoding
    /// them, so an appended entry can never be silently missed.
    pub const ALL: &'static [NodeState] = &[
        NodeState::Focused,
        NodeState::Disabled,
        NodeState::ReadOnly,
        NodeState::Required,
        NodeState::Hidden,
        NodeState::Modal,
        NodeState::Busy,
        NodeState::Visited,
        NodeState::Multiselectable,
        NodeState::Checkable,
        NodeState::Checked,
        NodeState::Mixed,
        NodeState::Expandable,
        NodeState::Expanded,
        NodeState::Selectable,
        NodeState::Selected,
        NodeState::Invalid,
        NodeState::InvalidGrammar,
        NodeState::InvalidSpelling,
        NodeState::InTransition,
        NodeState::Synthetic,
    ];

    /// Decode a wire value, by whole-value membership in the defined entries.
    pub fn from_wire(value: u32) -> Result<Self, crate::error::DecodeError> {
        match value {
            0 => Ok(NodeState::Focused),
            1 => Ok(NodeState::Disabled),
            2 => Ok(NodeState::ReadOnly),
            3 => Ok(NodeState::Required),
            4 => Ok(NodeState::Hidden),
            5 => Ok(NodeState::Modal),
            6 => Ok(NodeState::Busy),
            7 => Ok(NodeState::Visited),
            8 => Ok(NodeState::Multiselectable),
            9 => Ok(NodeState::Checkable),
            10 => Ok(NodeState::Checked),
            11 => Ok(NodeState::Mixed),
            12 => Ok(NodeState::Expandable),
            13 => Ok(NodeState::Expanded),
            14 => Ok(NodeState::Selectable),
            15 => Ok(NodeState::Selected),
            16 => Ok(NodeState::Invalid),
            17 => Ok(NodeState::InvalidGrammar),
            18 => Ok(NodeState::InvalidSpelling),
            32768 => Ok(NodeState::InTransition),
            32769 => Ok(NodeState::Synthetic),
            _ => Err(crate::error::DecodeError::InvalidEnumValue {
                interface: "vitrin_view",
                enum_name: "node_state",
                value,
            }),
        }
    }

    /// The wire value for this entry.
    pub fn to_wire(self) -> u32 {
        self as u32
    }
}
