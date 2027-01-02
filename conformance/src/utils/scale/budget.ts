export interface Budget {
  ms: number;
  warmUp: number;
  samples: number;
}

export interface Measured {
  times: number[];
  errors: number;
  note: string | null;
}

/** `ask` answers how long the request took, or null where it was refused. The warm-up spends the same budget, and one sample is taken however much of it is left. */
export async function measureWithin(
  budget: Budget,
  ask: (i: number) => Promise<number | null>,
  now: () => number = () => performance.now(),
): Promise<Measured> {
  const started = now();
  const spent = () => now() - started >= budget.ms;
  for (let i = 0; i < budget.warmUp && !spent(); i++) await ask(i);
  const times: number[] = [];
  let errors = 0;
  let asked = 0;
  do {
    const ms = await ask(asked++);
    if (ms === null) errors++;
    else times.push(ms);
  } while (asked < budget.samples && !spent());
  return {
    times,
    errors,
    note:
      asked < budget.samples
        ? `asked ${asked} of ${budget.samples} times within its budget of ${budget.ms / 1000} s`
        : null,
  };
}
