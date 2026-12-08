export const placements = [
  "Top left",
  "Top center",
  "Top right",
  "Bottom left",
  "Bottom center",
  "Bottom right",
] as const;

export type Placement = (typeof placements)[number];
