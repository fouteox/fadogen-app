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

export const PROJECT_CREATED = "project-created" as const;
export const PROJECT_DELETED = "project-deleted" as const;
export const PROJECT_UPDATED = "project-updated" as const;
export const SERVICE_INSTALL_COMPLETE = "service-install-complete" as const;
export const SERVICE_UPDATE_COMPLETE = "service-update-complete" as const;
export const SERVICE_STATUS_CHANGED = "service:status-changed" as const;
export const METADATA_LOADED = "metadata-loaded" as const;
export const PHP_DOWNLOAD_COMPLETE = "php-download-complete" as const;
export const COMPOSER_DOWNLOAD_COMPLETE = "composer-download-complete" as const;
export const NODE_DOWNLOAD_COMPLETE = "node-download-complete" as const;
export const BUN_DOWNLOAD_COMPLETE = "bun-download-complete" as const;
export const REVERB_INSTALL_COMPLETE = "reverb-install-complete" as const;
export const GARAGE_INSTALL_COMPLETE = "garage-install-complete" as const;
export const TYPESENSE_INSTALL_COMPLETE = "typesense-install-complete" as const;
export const MAILPIT_INSTALL_COMPLETE = "mailpit-install-complete" as const;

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
