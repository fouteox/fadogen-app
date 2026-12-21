import type { Team, TeamMember } from "@/types";

export const team: Team = {
  id: "demo",
  name: "My team",
  description: null,
  topicId: null,
  integrations: [],
  servers: [],
  deploymentSites: [],
  members: [],
  memberCount: 1,
  role: "admin",
  rotationRequired: false,
  blockedSiteSecrets: [],
  createdAt: "2026-01-01",
  updatedAt: "2026-01-01",
};

export const member: TeamMember = {
  publicKey: "demo-key",
  name: "Camille",
  role: "member",
  addedAt: "2026-01-01",
  signingIdentity: "",
};
