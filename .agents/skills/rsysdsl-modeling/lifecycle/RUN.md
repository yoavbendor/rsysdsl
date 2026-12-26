**This round makes the model run.** The model says what the system does; now let it do it and compare the run with the
sources. Read Pattern 12 of `references/PATTERNS.md` first (actions that change parts, laws, `Machine`). Your items are
what the run needs and what it shows to be wrong; the items this brief reserves for something else stay.

1. **Give each state something to do.** On entering and leaving it, an action switches what the sources say works
   then (a valve opens, a pump stops): `entry`, `exit`, `effect` on the state machine, `assign` in the action. What
   changes while time passes (a level, a temperature) is a law. The subject of the state machine is the part that owns
   all the parts its actions switch.
2. **Run it in a test of the crate** (`tests/run.rs`): start it with `Machine`, give it the events, let time pass, and
   take it from the start to the end, then once through each fault, from each state in which it can happen. In each
   state look at the values of the parts, not only at the name of the state, and check them with `assert!`.
3. **Read the run beside the sources and ask:** Does each step find what it needs (a level, a temperature, a choice
   made earlier) or was that taken away before? What starts it, what ends it? Is everything off that should be off,
   at the end and after each fault? Is there a count, a choice or a limit in the model that no step uses? Can the
   run end as if a step had been done that was not?
4. **The answer is in the sources, not in the test.** Look it up and model what they say. What they do not say stays
   open (`tbd_value`, or a TBD on the state); the test then sets a value of its own, in a variable whose name starts
   with `assumed_`. No assumed number goes into the model, and nothing in the model changes only to make a test pass.

In the notes, mark with `[run]` each item you would not have found without running, and say what the run showed.
