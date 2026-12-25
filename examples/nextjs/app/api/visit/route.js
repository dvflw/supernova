import { visit } from "../../../lib/status";

export async function POST() {
  return Response.json(await visit());
}
