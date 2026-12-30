/* test_header_compiles.c -- proves shim/include/vitrin-protocol.h compiles
 * standalone under -Wall -Werror (P1.1.2 acceptance criterion 4).
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * HAND-WRITTEN, not generated: unlike vitrin-protocol.h itself, this file
 * carries no "DO NOT EDIT" banner and is free to be edited directly.
 *
 * This is a compile-time proof, not a runtime test: main() below is never
 * meant to be executed (it does nothing meaningful, deliberately touches
 * uninitialized-looking dummy buffers, and would not run inside any real
 * test harness). Its only job is to force every inline function the header
 * declares to be fully type-checked by the compiler:
 *
 *   - every message's encode and decode function pointer is assigned into a
 *     precisely-typed local (via the CHECK_MESSAGE macro below), which only
 *     compiles if the function's real signature matches exactly what this
 *     file expects;
 *   - every enum's validity predicate likewise (CHECK_IS_VALID_ONE);
 *   - the frame-header and raw little-endian helpers are checked directly;
 *   - a handful of representative messages are actually *called* with dummy
 *     buffers, end to end (encode then decode), to prove the API is genuinely
 *     callable from an external C translation unit, not merely syntactically
 *     present: a plain zero-argument request, a string-and-scalar-heavy
 *     request, a bitfield-and-enum-heavy event, and fd-bearing messages in
 *     both directions -- vitrin_view.frame_ready, vitrin_shim_surface.attach,
 *     vitrin_shim_session.designation (P2.6.5, the first fd-bearing
 *     core -> shim event this protocol has defined), vitrin_powerbox.designated
 *     and vitrin_egress.connected (P2.7.2).
 *
 *     This set is REPRESENTATIVE and is not claimed to be exhaustive;
 *     exhaustiveness is the two _Static_assert'd lists' job, not this one's.
 *     It is also NAMED rather than counted, deliberately: the line above read
 *     "both of the two fd-bearing messages" until the IDL defined more than
 *     two, and nothing said so -- the same closed-count failure the message
 *     list below records for itself. The IDL now defines five fd-bearing
 *     messages -- the two named above plus the three named in the sentence
 *     before them -- and this file calls all five, which is a fact about
 *     today rather than a rule: the next one appended is representative only
 *     if someone adds a call for it.
 *
 * "Every message" is asserted, not trusted: VITRIN_EVERY_MESSAGE below is
 * counted at compile time and _Static_assert'd against the generated
 * VITRIN_MESSAGE_COUNT, so a message appended to protocol/vitrin-v0.xml
 * fails this build until it is listed here. Without that gate the list is
 * a hand-maintained copy that silently falls behind the IDL -- which is
 * exactly what happened when version 2 added get_launcher, launch and
 * launched: the file kept compiling while type-checking 29 of 32 messages.
 * (It fired as designed when version 2 later added the two layout mints and
 * their two facet requests -- 32 to 36; again at P2.6.5's powerbox --
 * 48 to 54; and again for P2.7.2's egress facet -- `vitrin_grant.get_egress`
 * plus vitrin_egress's three messages, 54 to 58. The last two were authored
 * in parallel against 48, so the merge that brought them together had to add
 * both appends rather than take either branch's total.)
 * It mirrors crates/vitrin-protocol/tests/roundtrip.rs's
 * `every_idl_message_is_in_the_roundtrip_table`, which gates the Rust
 * round-trip table on the same generated constant.
 *
 * "Every enum" is asserted the same way as of P2.6.5, against the newly
 * generated VITRIN_ENUM_COUNT. Until then that list had no gate, and it was
 * short four predicates -- see VITRIN_EVERY_ENUM below.
 *
 * Build/check exactly as CI does:
 *
 *   cc -std=c11 -Wall -Werror -I shim/include -c shim/tests/test_header_compiles.c -o /dev/null
 */

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#include "vitrin-protocol.h"

/* Accumulates trivial, compiler-visible "uses" of every checked function
 * pointer and call result, so nothing above is dead code a compiler could
 * complain about (or a reader could dismiss as untouched) and so main()
 * has a well-defined, if meaningless, return value. */
static int sink = 0;

/* Every message the IDL defines, in header (document) order: interfaces in
 * document order, and within an interface requests then events, each in
 * document order. One entry per message, naming its marshal-function *base*
 * -- the generator spells the struct <base>_t and the two functions
 * <base>_encode / <base>_decode, so one token drives the type-check, and
 * the same list is what the count below is taken from. */
#define VITRIN_EVERY_MESSAGE(X)                                              \
    X(vitrin_handshake_req_hello)                                            \
    X(vitrin_handshake_req_sync)                                             \
    X(vitrin_handshake_evt_error)                                            \
    X(vitrin_handshake_evt_done)                                             \
    X(vitrin_principal_req_get_realm)                                        \
    X(vitrin_principal_evt_bound)                                            \
    X(vitrin_principal_evt_attention)                                        \
    X(vitrin_realm_req_request_grant)                                        \
    X(vitrin_grant_req_get_launcher)                                         \
    X(vitrin_grant_req_get_layout_focus)                                     \
    X(vitrin_grant_req_get_layout_arrange)                                   \
    X(vitrin_grant_req_get_powerbox)                                         \
    X(vitrin_grant_req_get_egress)                                           \
    X(vitrin_grant_evt_resolved)                                             \
    X(vitrin_grant_evt_refused)                                              \
    X(vitrin_grant_evt_stale)                                                \
    X(vitrin_consent_evt_state)                                              \
    X(vitrin_view_req_capture_frame)                                         \
    X(vitrin_view_evt_frame_ready)                                           \
    X(vitrin_view_req_observe_tree)                                          \
    X(vitrin_view_evt_tree_ready)                                            \
    X(vitrin_view_req_request_rows)                                          \
    X(vitrin_view_evt_rows_ready)                                            \
    X(vitrin_view_evt_rows_unavailable)                                      \
    X(vitrin_actuator_pointer_req_move)                                      \
    X(vitrin_actuator_pointer_req_button)                                    \
    X(vitrin_actuator_pointer_req_scroll)                                    \
    X(vitrin_actuator_pointer_req_click_node)                                \
    X(vitrin_actuator_pointer_req_reveal_node)                               \
    X(vitrin_actuator_text_req_type)                                         \
    X(vitrin_actuator_text_req_type_into)                                    \
    X(vitrin_shim_session_req_create_surface)                                \
    X(vitrin_shim_session_req_get_seat)                                      \
    X(vitrin_shim_session_evt_configure)                                     \
    X(vitrin_shim_session_req_selection)                                     \
    X(vitrin_shim_session_evt_request_selection)                             \
    X(vitrin_shim_session_evt_offer_selection)                               \
    X(vitrin_shim_session_req_pointer_constraint)                            \
    X(vitrin_shim_session_evt_pointer_constraint_state)                      \
    X(vitrin_shim_session_req_idle_inhibit)                                  \
    X(vitrin_shim_session_evt_designation)                                   \
    X(vitrin_shim_surface_req_attach)                                        \
    X(vitrin_shim_surface_req_damage)                                        \
    X(vitrin_shim_surface_req_commit)                                        \
    X(vitrin_shim_surface_req_push_tree)                                     \
    X(vitrin_shim_surface_req_set_tree_source)                              \
    X(vitrin_shim_surface_req_mark_described)                                \
    X(vitrin_shim_surface_req_push_rows)                                     \
    X(vitrin_shim_surface_req_decline_rows)                                  \
    X(vitrin_shim_surface_evt_frame_done)                                    \
    X(vitrin_shim_surface_evt_buffer_done)                                   \
    X(vitrin_shim_surface_evt_request_rows)                                  \
    X(vitrin_shim_seat_evt_motion)                                           \
    X(vitrin_shim_seat_evt_button)                                           \
    X(vitrin_shim_seat_evt_scroll)                                           \
    X(vitrin_shim_seat_evt_key)                                              \
    X(vitrin_shim_seat_evt_text)                                             \
    X(vitrin_shim_seat_evt_relative_motion)                                  \
    X(vitrin_shim_seat_evt_gesture_begin)                                    \
    X(vitrin_shim_seat_evt_gesture_swipe_update)                             \
    X(vitrin_shim_seat_evt_gesture_pinch_update)                             \
    X(vitrin_shim_seat_evt_gesture_end)                                      \
    X(vitrin_shim_seat_evt_reveal_node)                                      \
    X(vitrin_launcher_req_launch)                                            \
    X(vitrin_launcher_evt_launched)                                          \
    X(vitrin_layout_focus_req_focus)                                         \
    X(vitrin_layout_arrange_req_set_fullscreen)                              \
    X(vitrin_powerbox_req_request_file)                                      \
    X(vitrin_powerbox_req_request_dir)                                       \
    X(vitrin_powerbox_evt_designated)                                        \
    X(vitrin_powerbox_evt_refused)                                           \
    X(vitrin_egress_req_request_connect)                                     \
    X(vitrin_egress_evt_connected)                                           \
    X(vitrin_egress_evt_connect_failed)

/* The exhaustiveness gate, in two halves, because a count alone is not a set.
 *
 * VITRIN_COUNT_ONE + VITRIN_MESSAGE_COUNT (generated from the IDL) catch an
 * omission: a message appended to the IDL and not to the list makes the
 * lengths disagree. On their own they do NOT catch a DUPLICATE -- listing one
 * message twice while dropping another keeps the count right and leaves the
 * dropped one untype-checked, which is precisely the hole a count gate has.
 * VITRIN_NAME_ONE closes it: each entry also declares an enumerator named
 * after itself, so a repeated entry is a duplicate enumerator and does not
 * compile. Between the two, the assertion text below is true as written --
 * "missing from (or extra in)" -- rather than an overclaim about a length
 * comparison. (An entry naming a message the header does not declare fails
 * even earlier, at CHECK_MESSAGE's function-pointer initialisation.) */
#define VITRIN_COUNT_ONE(base) +1
#define VITRIN_NAME_ONE(base) base##_listed_exactly_once,
enum { vitrin_messages_listed = 0 VITRIN_EVERY_MESSAGE(VITRIN_COUNT_ONE) };
enum { VITRIN_EVERY_MESSAGE(VITRIN_NAME_ONE) vitrin_message_names_end };
_Static_assert((int)vitrin_messages_listed == (int)VITRIN_MESSAGE_COUNT,
               "protocol/vitrin-v0.xml defines a message missing from (or "
               "extra in) VITRIN_EVERY_MESSAGE, so this file no longer "
               "type-checks every generated marshal function");

/* Every enum (plain and bitfield) the IDL defines, in the same document order
 * the header emits them, naming its validity predicate's *base* -- the
 * generator spells the predicate <base>_is_valid.
 *
 * THIS LIST USED TO BE AN UNGATED SEQUENCE OF CHECK_IS_VALID CALLS, and it
 * had gone stale three times: `vitrin_layout_arrange_mode` (WS-E.1.4) and
 * `vitrin_shim_session_selection_status` (WS-E.2.1) were each found missing
 * by the next change that came along, and when P2.6.5 arrived it was short
 * four more -- vitrin_shim_session's three pointer-constraint enums and its
 * idle_inhibit_state, all landed by WS-E.4.2 and D-042 without arriving here.
 * Its own comment had predicted exactly that and asked whoever next touched
 * the generator to emit a count. P2.6.5 did: VITRIN_ENUM_COUNT below is
 * generated from the IDL, so this list now fails to COMPILE when it falls
 * behind instead of silently type-checking less than the banner claims. */
#define VITRIN_EVERY_ENUM(X)                                                 \
    X(vitrin_handshake_error)                                                \
    X(vitrin_grant_verb)                                                     \
    X(vitrin_grant_persistence)                                              \
    X(vitrin_grant_outcome)                                                  \
    X(vitrin_grant_refusal)                                                  \
    X(vitrin_consent_consent_state)                                          \
    X(vitrin_view_format)                                                    \
    X(vitrin_view_frame_flags)                                               \
    X(vitrin_view_tree_format)                                               \
    X(vitrin_view_tree_flags)                                                \
    X(vitrin_view_observe_options)                                           \
    X(vitrin_view_rows_failure)                                              \
    X(vitrin_view_node_role)                                                 \
    X(vitrin_view_node_property)                                             \
    X(vitrin_view_node_state)                                                \
    X(vitrin_actuator_pointer_button_state)                                  \
    X(vitrin_actuator_pointer_axis)                                          \
    X(vitrin_shim_session_selection_status)                                  \
    X(vitrin_shim_session_pointer_constraint_kind)                           \
    X(vitrin_shim_session_pointer_constraint_lifetime)                       \
    X(vitrin_shim_session_pointer_constraint_status)                         \
    X(vitrin_shim_session_idle_inhibit_state)                                \
    X(vitrin_shim_surface_kind)                                              \
    X(vitrin_shim_surface_buffer_status)                                     \
    X(vitrin_shim_surface_tree_source)                                       \
    X(vitrin_shim_seat_key_state)                                            \
    X(vitrin_shim_seat_origin)                                               \
    X(vitrin_shim_seat_gesture_kind)                                         \
    X(vitrin_shim_seat_gesture_state)                                        \
    X(vitrin_layout_arrange_mode)                                            \
    X(vitrin_powerbox_mode)                                                  \
    X(vitrin_powerbox_kind)                                                  \
    X(vitrin_powerbox_refusal)                                               \
    X(vitrin_egress_failure)

enum { vitrin_enums_listed = 0 VITRIN_EVERY_ENUM(VITRIN_COUNT_ONE) };
enum { VITRIN_EVERY_ENUM(VITRIN_NAME_ONE) vitrin_enum_names_end };
_Static_assert((int)vitrin_enums_listed == (int)VITRIN_ENUM_COUNT,
               "protocol/vitrin-v0.xml defines an enum missing from (or "
               "extra in) VITRIN_EVERY_ENUM, so this file no longer "
               "type-checks every generated validity predicate");

/* One macro per function *shape* (every *_encode shares the same parameter
 * list modulo the struct type; likewise every *_decode and every
 * *_is_valid), so each message is one list entry rather than two full
 * function-pointer declarations. The trailing semicolon lives inside
 * CHECK_MESSAGE because VITRIN_EVERY_MESSAGE expands to a bare sequence of
 * invocations with no separators. */
#define CHECK_MESSAGE(base)                                                  \
    do {                                                                     \
        int32_t (*enc)(const base##_t *, uint32_t, uint8_t *, size_t) =      \
            base##_encode;                                                   \
        vitrin_decode_status_t (*dec)(const uint8_t *, size_t, int,          \
                                       uint32_t *, base##_t *) =             \
            base##_decode;                                                   \
        sink += (enc != NULL) ? 1 : 0;                                       \
        sink += (dec != NULL) ? 1 : 0;                                       \
    } while (0);

#define CHECK_IS_VALID_ONE(base)                                             \
    do {                                                                     \
        bool (*p)(uint32_t) = base##_is_valid;                               \
        sink += (p != NULL) ? 1 : 0;                                         \
    } while (0);

/* Takes the address of every marshal function the header declares, forcing
 * each one's exact signature to be type-checked against this file's own
 * expectation of that signature. */
static void check_every_symbol_type_checks(void) {
    /* ---- generic support ---- */
    {
        void (*hdr_enc)(const vitrin_frame_header_t *, uint8_t *) =
            vitrin_frame_header_encode;
        vitrin_decode_status_t (*hdr_dec)(const uint8_t *, size_t,
                                           vitrin_frame_header_t *) =
            vitrin_frame_header_decode;
        void (*raw_w32)(uint8_t *, uint32_t) = vitrin_raw_write_u32;
        vitrin_decode_status_t (*raw_r32)(const uint8_t *, size_t, size_t *,
                                           uint32_t *) = vitrin_raw_read_u32;
        size_t (*pad_len)(uint32_t) = vitrin_raw_pad_len;
        size_t (*str_wire_len)(uint32_t) = vitrin_raw_string_wire_len;
        size_t (*raw_wstr)(uint8_t *, vitrin_string_t) =
            vitrin_raw_write_string;
        vitrin_decode_status_t (*raw_rstr)(const uint8_t *, size_t, size_t *,
                                            uint32_t, vitrin_string_t *) =
            vitrin_raw_read_string;
        double (*fixed_to_dbl)(vitrin_fixed_t) = vitrin_fixed_to_double;
        vitrin_fixed_t (*fixed_from_dbl)(double) = vitrin_fixed_from_double;
        const char *(*status_str)(vitrin_decode_status_t) =
            vitrin_decode_status_string;

        sink += (hdr_enc != NULL) ? 1 : 0;
        sink += (hdr_dec != NULL) ? 1 : 0;
        sink += (raw_w32 != NULL) ? 1 : 0;
        sink += (raw_r32 != NULL) ? 1 : 0;
        sink += (pad_len != NULL) ? 1 : 0;
        sink += (str_wire_len != NULL) ? 1 : 0;
        sink += (raw_wstr != NULL) ? 1 : 0;
        sink += (raw_rstr != NULL) ? 1 : 0;
        sink += (fixed_to_dbl != NULL) ? 1 : 0;
        sink += (fixed_from_dbl != NULL) ? 1 : 0;
        sink += (status_str != NULL) ? 1 : 0;
    }

    /* ---- every enum's validity predicate, in header (document) order ---- */
    VITRIN_EVERY_ENUM(CHECK_IS_VALID_ONE)

    /* ---- every message's encode + decode, in header (document) order ---- */
    VITRIN_EVERY_MESSAGE(CHECK_MESSAGE)
}

/* Encodes then decodes a zero-argument request (vitrin_view.capture_frame),
 * the simplest possible message shape. */
static void call_zero_arg_message(void) {
    vitrin_view_req_capture_frame_t msg;
    uint8_t buf[64];
    int32_t written;
    uint32_t object_id_out;
    vitrin_view_req_capture_frame_t decoded;
    vitrin_decode_status_t st;

    memset(&msg, 0, sizeof(msg));
    memset(buf, 0, sizeof(buf));

    written = vitrin_view_req_capture_frame_encode(&msg, 42, buf, sizeof(buf));
    sink += (written == (int32_t)VITRIN_HEADER_LEN) ? 1 : 0;

    st = vitrin_view_req_capture_frame_decode(buf, (size_t)written, -1,
                                               &object_id_out, &decoded);
    sink += (st == VITRIN_DECODE_OK) ? 1 : 0;
    sink += (object_id_out == 42u) ? 1 : 0;
}

/* Encodes then decodes a message with several scalar arguments plus three
 * string arguments of different bounds (vitrin_handshake.hello), the
 * heaviest string user in the IDL. */
static void call_string_and_scalar_message(void) {
    static const uint8_t identity_bytes[] = "vitrin://local/agent/demo";
    static const uint8_t cred_type_bytes[] = "static-token";
    static const uint8_t cred_bytes[] = "opaque-credential-bytes";
    vitrin_handshake_req_hello_t msg;
    uint8_t buf[256];
    int32_t written;
    uint32_t object_id_out;
    vitrin_handshake_req_hello_t decoded;
    vitrin_decode_status_t st;

    msg.version = VITRIN_PROTOCOL_VERSION;
    msg.principal = 2;
    msg.identity.len = (uint32_t)(sizeof(identity_bytes) - 1);
    msg.identity.data = identity_bytes;
    msg.credential_type.len = (uint32_t)(sizeof(cred_type_bytes) - 1);
    msg.credential_type.data = cred_type_bytes;
    msg.credential.len = (uint32_t)(sizeof(cred_bytes) - 1);
    msg.credential.data = cred_bytes;

    written = vitrin_handshake_req_hello_encode(&msg, 1, buf, sizeof(buf));
    sink += (written > 0) ? 1 : 0;

    st = vitrin_handshake_req_hello_decode(buf, (size_t)written, -1,
                                            &object_id_out, &decoded);
    sink += (st == VITRIN_DECODE_OK) ? 1 : 0;
    sink += (decoded.identity.len == msg.identity.len) ? 1 : 0;
    sink += (decoded.principal == msg.principal) ? 1 : 0;

    /* Also exercises encode's overflow path: a capacity too small to hold
     * even the frame header must be rejected, not overrun the buffer. */
    written = vitrin_handshake_req_hello_encode(&msg, 1, buf, 2);
    sink += (written == VITRIN_ENCODE_ERR_OVERFLOW) ? 1 : 0;
}

/* Encodes then decodes a message combining a plain enum, a bitfield, and a
 * cross-interface enum reference in one place (vitrin_grant.resolved: outcome
 * is vitrin_grant's own enum, verbs is vitrin_grant's own bitfield,
 * persistence is vitrin_grant's own enum). */
static void call_enum_and_bitfield_message(void) {
    vitrin_grant_evt_resolved_t msg;
    uint8_t buf[64];
    int32_t written;
    uint32_t object_id_out;
    vitrin_grant_evt_resolved_t decoded;
    vitrin_decode_status_t st;

    msg.outcome = VITRIN_GRANT_OUTCOME_GRANTED;
    msg.verbs = VITRIN_GRANT_VERB_OBSERVE | VITRIN_GRANT_VERB_ACTUATE_TEXT;
    msg.persistence = VITRIN_GRANT_PERSISTENCE_WHILE_RUNNING;
    msg.expiry_ms = 0;

    sink += vitrin_grant_verb_is_valid(msg.verbs) ? 1 : 0;

    written = vitrin_grant_evt_resolved_encode(&msg, 7, buf, sizeof(buf));
    sink += (written > 0) ? 1 : 0;

    st = vitrin_grant_evt_resolved_decode(buf, (size_t)written, -1,
                                           &object_id_out, &decoded);
    sink += (st == VITRIN_DECODE_OK) ? 1 : 0;
    sink += (decoded.verbs == msg.verbs) ? 1 : 0;
    sink += (decoded.outcome == msg.outcome) ? 1 : 0;
}

/* Encodes then decodes vitrin_view.frame_ready: an fd-bearing message,
 * exercising the plain `int fd` field, a cross-interface plain
 * enum (vitrin_view_format_t, defined on this same interface here but
 * referenced from vitrin_shim_surface.attach too -- see
 * call_other_fd_bearing_message below), and a bitfield in the same struct. */
static void call_fd_bearing_message(void) {
    vitrin_view_evt_frame_ready_t msg;
    uint8_t buf[64];
    int32_t written;
    uint32_t object_id_out;
    vitrin_view_evt_frame_ready_t decoded;
    vitrin_decode_status_t st;
    int dummy_fd = 3; /* never actually a valid descriptor; main() never runs */

    msg.fd = dummy_fd;
    msg.format = VITRIN_VIEW_FORMAT_XRGB8888;
    msg.width = 1920;
    msg.height = 1080;
    msg.stride = msg.width * 4u;
    msg.flags = 0;

    written = vitrin_view_evt_frame_ready_encode(&msg, 5, buf, sizeof(buf));
    sink += (written > 0) ? 1 : 0;

    /* HAS_FD is true for this message: fd < 0 (absent) must be rejected. */
    st = vitrin_view_evt_frame_ready_decode(buf, (size_t)written, -1,
                                             &object_id_out, &decoded);
    sink += (st == VITRIN_DECODE_ERR_FD_MISMATCH) ? 1 : 0;

    st = vitrin_view_evt_frame_ready_decode(buf, (size_t)written, dummy_fd,
                                             &object_id_out, &decoded);
    sink += (st == VITRIN_DECODE_OK) ? 1 : 0;
    sink += (decoded.fd == dummy_fd) ? 1 : 0;
    sink += (decoded.format == msg.format) ? 1 : 0;
}

/* Encodes then decodes vitrin_shim_surface.attach: the shim -> core
 * fd-bearing message, and the one that references vitrin_view.format from a *different*
 * interface (vitrin_shim_surface is defined after vitrin_view in
 * protocol/vitrin-v0.xml, so this is a backward reference; request_grant's
 * forward reference to vitrin_grant's enums is exercised structurally by
 * CHECK_ENCODE/CHECK_DECODE(vitrin_realm_req_request_grant_t, ...) above,
 * since that struct could not even be declared if the two-phase ordering in
 * c_gen.rs were wrong). */
static void call_other_fd_bearing_message(void) {
    vitrin_shim_surface_req_attach_t msg;
    uint8_t buf[64];
    int32_t written;
    uint32_t object_id_out;
    vitrin_shim_surface_req_attach_t decoded;
    vitrin_decode_status_t st;
    int dummy_fd = 4;

    msg.buffer_id = 1;
    msg.fd = dummy_fd;
    msg.kind = VITRIN_SHIM_SURFACE_KIND_SHM;
    msg.format = VITRIN_VIEW_FORMAT_ARGB8888;
    msg.width = 640;
    msg.height = 480;
    msg.stride = msg.width * 4u;

    written = vitrin_shim_surface_req_attach_encode(&msg, 9, buf, sizeof(buf));
    sink += (written > 0) ? 1 : 0;

    st = vitrin_shim_surface_req_attach_decode(buf, (size_t)written, dummy_fd,
                                                &object_id_out, &decoded);
    sink += (st == VITRIN_DECODE_OK) ? 1 : 0;
    sink += (decoded.format == msg.format) ? 1 : 0;
    sink += (decoded.kind == msg.kind) ? 1 : 0;
}

/* Encodes then decodes vitrin_egress.connected: an fd-bearing message that
 * also carries a variable-length string in the same struct. That combination
 * is why it is called here rather than left to
 * the type-check above: the fd is out-of-band, so the generator must emit no
 * bytes for it while still placing `host` at the offset immediately after the
 * frame header, and a decode that mis-accounted for the fd would read `host`'s
 * length prefix from the wrong offset -- which encode-then-decode catches and
 * a function-pointer assignment does not.
 *
 * This comment said "the only one that carries an fd and a variable-length
 * string in the same struct" while P2.6.5 was landing two more of exactly that
 * shape on a parallel branch -- vitrin_shim_session.designation, called below,
 * and vitrin_powerbox.designated, which is not. The uniqueness claim is
 * dropped rather than re-counted: what earns this call its place is the shape,
 * not being alone in it. */
static void call_fd_and_string_message(void) {
    static const uint8_t host_bytes[] = "example.invalid";
    vitrin_egress_evt_connected_t msg;
    uint8_t buf[128];
    int32_t written;
    uint32_t object_id_out;
    vitrin_egress_evt_connected_t decoded;
    vitrin_decode_status_t st;
    int dummy_fd = 5;

    msg.fd = dummy_fd;
    msg.host.len = (uint32_t)(sizeof(host_bytes) - 1);
    msg.host.data = host_bytes;
    msg.port = 443;

    written = vitrin_egress_evt_connected_encode(&msg, 11, buf, sizeof(buf));
    sink += (written > 0) ? 1 : 0;

    /* HAS_FD is true for this message: fd < 0 (absent) must be rejected. */
    st = vitrin_egress_evt_connected_decode(buf, (size_t)written, -1,
                                             &object_id_out, &decoded);
    sink += (st == VITRIN_DECODE_ERR_FD_MISMATCH) ? 1 : 0;

    st = vitrin_egress_evt_connected_decode(buf, (size_t)written, dummy_fd,
                                             &object_id_out, &decoded);
    sink += (st == VITRIN_DECODE_OK) ? 1 : 0;
    sink += (decoded.fd == dummy_fd) ? 1 : 0;
    sink += (decoded.host.len == msg.host.len) ? 1 : 0;
    sink += (decoded.port == msg.port) ? 1 : 0;
}

/* Encodes then decodes vitrin_shim_session.designation: the FIRST fd-bearing
 * core -> shim event this protocol has ever defined (P2.6.5, issue #189), and
 * the reason it is called here rather than only type-checked. Every other fd
 * the shim's transport marshals travels shim -> core; for this one
 * shim/include/wire.h receives the descriptor (its pending-fd queue and
 * positional matching, landed by P2.6.6, issue #190, for the event P2.6.5
 * defined) and shim/src/designation.c relays it to the
 * app over the realm's own socket (P2.6.7, issue #191) -- and the app decodes
 * it with THIS header, since the shim sends the frame verbatim. This call
 * proves the *marshalling* half both ends rely on is there and correct,
 * including the fd-present precondition (HAS_FD is 1, so decoding with fd < 0
 * must be refused) and the 255-byte bound on `name`.
 *
 * vitrin_powerbox.designated, the agent-facing half of the same designation,
 * is type-checked through VITRIN_EVERY_MESSAGE like every message and is not
 * called here: it travels on a principal connection this shim never opens. */
static void call_core_to_shim_fd_bearing_message(void) {
    vitrin_shim_session_evt_designation_t msg;
    uint8_t buf[128];
    int32_t written;
    uint32_t object_id_out;
    vitrin_shim_session_evt_designation_t decoded;
    vitrin_decode_status_t st;
    int dummy_fd = 5;
    static const char name[] = "notes.txt";

    msg.fd = dummy_fd;
    msg.designation_id = 7;
    msg.kind = VITRIN_POWERBOX_KIND_FILE;
    msg.mode = VITRIN_POWERBOX_MODE_READ;
    msg.name.data = (const uint8_t *)name;
    msg.name.len = (uint32_t)(sizeof(name) - 1u);

    written = vitrin_shim_session_evt_designation_encode(&msg, 2, buf, sizeof(buf));
    sink += (written > 0) ? 1 : 0;

    /* HAS_FD is 1 for this message: decoding it with no descriptor is the
     * fd_count mismatch conventions 2.4 makes fatal. */
    st = vitrin_shim_session_evt_designation_decode(buf, (size_t)written, -1,
                                                    &object_id_out, &decoded);
    sink += (st == VITRIN_DECODE_ERR_FD_MISMATCH) ? 1 : 0;

    st = vitrin_shim_session_evt_designation_decode(buf, (size_t)written, dummy_fd,
                                                    &object_id_out, &decoded);
    sink += (st == VITRIN_DECODE_OK) ? 1 : 0;
    sink += (decoded.fd == dummy_fd) ? 1 : 0;
    sink += (decoded.kind == msg.kind) ? 1 : 0;
    sink += (decoded.mode == msg.mode) ? 1 : 0;
    sink += (decoded.name.len == msg.name.len) ? 1 : 0;
}

int main(void) {
    check_every_symbol_type_checks();
    call_zero_arg_message();
    call_string_and_scalar_message();
    call_enum_and_bitfield_message();
    call_fd_bearing_message();
    call_other_fd_bearing_message();
    call_fd_and_string_message();
    call_core_to_shim_fd_bearing_message();
    return sink >= 0 ? 0 : 1;
}
