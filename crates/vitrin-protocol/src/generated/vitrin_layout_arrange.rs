// SPDX-License-Identifier: Apache-2.0
//
// GENERATED FILE -- DO NOT EDIT BY HAND.
//
// Source: protocol/vitrin-v0.xml
// Regenerate with: cargo xtask codegen

//! Interface `vitrin_layout_arrange`, version 1.
//!
//! arrangement facet

pub const INTERFACE_NAME: &str = "vitrin_layout_arrange";
pub const INTERFACE_VERSION: u32 = 1;

/// Every request on this interface exercises the grant verb `layout_arrange`.
pub const VERB: &str = "layout_arrange";

pub mod requests {

    /// Request `set_fullscreen` (opcode 0) on `vitrin_layout_arrange`.
    ///
    /// fill the output, or compose at the app's own size
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetFullscreen {
        /// fullscreen or windowed
        pub mode: crate::generated::vitrin_layout_arrange::Mode,
    }

    impl SetFullscreen {
        pub const OPCODE: u8 = 0;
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
            crate::wire::write_uint(&mut out, self.mode.to_wire());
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
            let mode = crate::generated::vitrin_layout_arrange::Mode::from_wire(
                crate::wire::read_uint(bytes, &mut pos)?,
            )?;
            if pos != bytes.len() {
                return Err(crate::error::DecodeError::TrailingBytes {
                    consumed: pos,
                    total: bytes.len(),
                });
            }
            Ok((header.object_id, SetFullscreen { mode }))
        }
    }
}

/// Enum `mode` on `vitrin_layout_arrange`.
///
/// the two arrangements this scene can express
///
/// Plain enum: a wire value MUST exactly equal one defined entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum Mode {
    /// compose the realm's view at the size its own app last committed, letterboxed centered and unscaled inside the output
    Windowed = 0,
    /// configure the realm's view to the output's USABLE size - the output minus whatever rows the core reserves for its own always-present chrome - so the app fills every pixel of the output that is the app's to fill
    Fullscreen = 1,
}

impl Mode {
    /// Every defined entry, in document order. Lets generic code (property
    /// tests, a future C backend) enumerate valid values without hardcoding
    /// them, so an appended entry can never be silently missed.
    pub const ALL: &'static [Mode] = &[Mode::Windowed, Mode::Fullscreen];

    /// Decode a wire value, by whole-value membership in the defined entries.
    pub fn from_wire(value: u32) -> Result<Self, crate::error::DecodeError> {
        match value {
            0 => Ok(Mode::Windowed),
            1 => Ok(Mode::Fullscreen),
            _ => Err(crate::error::DecodeError::InvalidEnumValue {
                interface: "vitrin_layout_arrange",
                enum_name: "mode",
                value,
            }),
        }
    }

    /// The wire value for this entry.
    pub fn to_wire(self) -> u32 {
        self as u32
    }
}
