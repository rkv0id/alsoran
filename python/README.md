# alsoran for Python

```python
import alsoran

run = alsoran.start(project="brain", experiment="lookahead-sweep",
                    variant="lookahead-4", repeat={"seed": 7}, config=cfg)
for step, batch in enumerate(stream):
    run.log(step, loss=learn(batch))
run.number("mistakes_after_1000", mistakes)
run.histogram("weights", model.weights, step)
run.finish()
```

The tracker's address comes from `url=` or `ALSORAN_URL`. With neither, a run only writes its
file under `~/.alsoran` (or `ALSORAN_DIR`). `python -m alsoran replay` sends what is left there.

A log call copies a line into memory. Nothing here waits on the network or raises.
