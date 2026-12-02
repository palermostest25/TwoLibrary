/*
 * TwoLibrary native bridge, ABI version 1.
 *
 * All requests and responses are UTF-8 JSON strings. Every string returned
 * by the library must be released with tl_free(). Calls are blocking and
 * must not be made on a UI thread. No function writes to a vendor database
 * unless the request is an explicit apply of a stored, previewed plan.
 *
 * Request:  {"cmd": "<command>", "data_dir": "<optional path>",
 *            "keys": {"rekordbox": "...", "onelibrary": "..."}, "args": {...}}
 * Response: {"ok": true, "result": ...} or {"ok": false, "error": "..."}
 *
 * Commands: version, doctor, status, config_get, config_set, scan, sync_plan,
 * sync_apply, conflicts, resolve_conflict, switch, xml_export, usb_inspect,
 * usb_plan, usb_apply, usb_verify, usb_recover, usb_eject, journal, profiles.
 */
#ifndef TWOLIBRARY_H
#define TWOLIBRARY_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define TL_ABI_VERSION 1

typedef void (*tl_status_callback)(const char *status_json, void *context);

uint32_t tl_abi_version(void);
char *tl_call(const char *request_json);
void tl_free(char *s);

/* Start the background agent on its own thread. Returns an opaque handle or
 * NULL (for example when another agent already runs). The callback receives
 * status JSON on the agent thread; copy it before returning. */
void *tl_agent_start(const char *request_json, tl_status_callback callback, void *context);
void tl_agent_stop(void *handle);

#ifdef __cplusplus
}
#endif

#endif
