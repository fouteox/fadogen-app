// Tauri event names — must match constants in src-tauri/src/shared/constants.rs

export const TEAM_BLOB_UPDATED = "team:blob-updated" as const;
export const TEAM_PEER_CONNECTED = "team:peer-connected" as const;
export const TEAM_PEER_DISCONNECTED = "team:peer-disconnected" as const;

export const INVITE_JOIN_REQUEST = "invite:join-request-received" as const;
export const INVITE_VERIFICATION_CODE = "invite:verification-code" as const;
export const INVITE_JOIN_ACCEPTED = "invite:join-accepted" as const;
export const INVITE_JOIN_REJECTED = "invite:join-rejected" as const;

export const TEAM_EVICTED = "team:evicted" as const;
export const PERSONAL_BLOB_UPDATED = "personal:blob-updated" as const;

export const MODE_CHANGED = "mode:changed" as const;
export const SERVICES_READY = "services:ready" as const;
export const TUNNEL_STATE = "tunnel:state" as const;

export interface TeamBlobUpdatedPayload {
  teamId: string;
}

export interface TeamPeerPayload {
  teamId: string;
  nodeId: string;
}

export interface InviteJoinRequestPayload {
  inviteId: string;
  displayName: string;
  agePublicKey: string;
  timeoutSecs: number;
}

export interface InviteVerificationCodePayload {
  code: string;
  timeoutSecs: number;
}

export interface InviteJoinAcceptedPayload {
  teamId: string;
}

export interface InviteJoinRejectedPayload {
  reason: string;
}

export interface TeamEvictedPayload {
  teamId: string;
}
