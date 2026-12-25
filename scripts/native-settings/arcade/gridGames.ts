import type { GridArcade } from "./gridArcade";
import { createPacmanArcade } from "./pacmanArcade";
import { createSnakeArcade } from "./snakeArcade";

export type GridGame = {
  /**
   * Idle-band brightness vs a full game. Maze games fill the grid, so they
   * run quieter than a sparse one like snake.
   */
  idleDim: number;
  create: () => GridArcade;
};

/** Order must match the slider in `crates/natsu-gpui/src/arcade.rs`. */
export const GRID_GAMES: readonly GridGame[] = [
  {
    idleDim: 0.2,
    create: createPacmanArcade,
  },
  {
    idleDim: 0.65,
    create: createSnakeArcade,
  },
];
