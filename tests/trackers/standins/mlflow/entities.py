class Metric:
    def __init__(self, key, value, timestamp, step, **kwargs):
        self.key = key
        self.value = value
        self.timestamp = timestamp
        self.step = step
