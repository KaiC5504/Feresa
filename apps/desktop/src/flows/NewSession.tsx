import type { AppState } from "../state/app";
import { withoutChats } from "../state/projects";

/** The project a new session goes in: the given one, else the one in view, else the first. */
export function newSessionProject(state: AppState, projectId?: string) {
  return projectId ?? state.selectedProject()?.id ?? withoutChats(state.projects())[0]?.id;
}
