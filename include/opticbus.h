/* OpticBus C ABI (v1). Pure local IPC; no network. */
#ifndef OPTICBUS_H
#define OPTICBUS_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

#define OPTIC_ABI_VERSION 1u
#define OPTIC_TELEMETRY_BYTES 7360u
#define OPTIC_STATUS_LID_CLOSED 0x02u
#define OPTIC_MODALITY_GUARD 1u
#define OPTIC_MODALITY_HEAD_EYE 2u
#define OPTIC_MODALITY_HAND 3u

typedef struct OpticReader OpticReader;
typedef struct OpticClient OpticClient;

typedef struct OpticTelemetrySummary {
    uint32_t abi_version;
    uint64_t timestamp_us;
    uint32_t e2e_latency_us;
    uint8_t face_count;
    uint8_t hand_count;
    uint8_t intruder_alert;
    uint8_t face_valid;
    float face_confidence;
    float eye_center_raw_mm[3];
    float head_euler_deg[3];
    float gaze_raw_rad[2];
    float gaze_screen_uv[2];
    float gaze_confidence;
    uint8_t status_flags;
} OpticTelemetrySummary;

uint32_t optic_abi_version(void);

/* Telemetry mailbox */
OpticReader *optic_reader_open(void);
int optic_reader_latest_raw(const OpticReader *reader, void *out, size_t out_len);
int optic_reader_latest_summary(const OpticReader *reader, OpticTelemetrySummary *out);
void optic_reader_close(OpticReader *reader);

/* Control pipe / leases */
OpticClient *optic_client_open(void);
void optic_client_close(OpticClient *client);
uint64_t optic_client_acquire(OpticClient *client, uint8_t modality);
int optic_client_heartbeat(OpticClient *client, uint8_t modality, uint64_t lease_id);
int optic_client_release(OpticClient *client, uint8_t modality, uint64_t lease_id);
uint64_t optic_client_submit_anchor(OpticClient *client, uint64_t lease_id,
                                    float target_u, float target_v,
                                    uint64_t frame_timestamp_us);
int optic_client_query_gaze_stats(OpticClient *client, uint64_t *out_anchors,
                                  float *out_residual_uv);

#ifdef __cplusplus
}
#endif

#endif
