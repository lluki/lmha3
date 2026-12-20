let CONFIG = {
  start_hour: 1,
  end_hour: 6,
  timeout: 3600,
  interval: 1800000 // 30 min
};

let disconnect_time = null;

Timer.set(CONFIG.interval, true, function() {
  let mqtt = Shelly.getComponentStatus("mqtt");
  let sys = Shelly.getComponentStatus("sys");

  if (mqtt && mqtt.connected) {
    disconnect_time = null;
    return;
  }

  if (!sys) return;
  if (disconnect_time === null) disconnect_time = sys.uptime;

  // If offline for at least 1 hour
  if ((sys.uptime - disconnect_time) >= CONFIG.timeout) {
    if (!sys.time) return;
    let hour = parseInt(sys.time.split(":")[0], 10);
    if (isNaN(hour)) return;

    let should_be_on = (hour >= CONFIG.start_hour && hour < CONFIG.end_hour);

    print("Failsafe active. Hour:", hour, "Setting:", should_be_on);
    Shelly.call("Switch.Set", { id: 0, on: should_be_on });
  }
});
