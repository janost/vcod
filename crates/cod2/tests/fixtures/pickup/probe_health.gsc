// The health items a script spawns (cod2-combat.md 6.3.3): the client stands
// still and each step sets its health and max health, then spawns an item at
// its feet: 10 and 50 percent, the cap, one refused at full health and taken
// once hurt, two max healths other than 100, and an item with a `count`.
//   PROBE_GSC=crates/cod2/tests/fixtures/pickup/probe_health.gsc \
//   tools/run_probe_cod2.sh still mp_toujane -299 997 43 90 <out>
main()
{
	level.callbackStartGameType = ::startGameType;
	level.callbackPlayerConnect = ::playerConnect;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::nothing;
	level.callbackPlayerKilled = ::nothing;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

startGameType()
{
	precacheItem("thompson_mp");
	precacheItem("item_health_small");
	precacheItem("item_health_large");
	game["state"] = "playing";
}

playerConnect()
{
	self waittill("begin");
	self.sessionteam = "none";
	self.sessionstate = "playing";
	self.spectatorclient = -1;
	self.archivetime = 0;
	self.psoffsettime = 0;
	self.statusicon = "";
	self.maxhealth = 100;
	self.health = 100;
	at = (getCvarFloat("probe_x"), getCvarFloat("probe_y"), getCvarFloat("probe_z"));
	self spawn(at, (0, getCvarFloat("probe_yaw"), 0));
	self giveWeapon("thompson_mp");
	self setSpawnWeapon("thompson_mp");
	logPrint("PROBE spawned " + self.origin + "\n");
	wait 1;
	self step("item_health_small", 30, 100, 0);
	self step("item_health_large", 30, 100, 0);
	self step("item_health_large", 80, 100, 0);
	self step("item_health_small", 100, 100, 0);
	self step("item_health_small", 50, 150, 0);
	self step("item_health_large", 1, 40, 0);
	self step("item_health_small", 30, 100, 5);
	logPrint("PROBE done\n");
}

step(class, health, max, count)
{
	self.maxhealth = max;
	self.health = health;
	it = spawn(class, self.origin + (0, 0, 1));
	if(count)
		it.count = count;
	logPrint("PROBE step " + class + " at " + health + " of " + max + "\n");
	self thread watch(it);
	wait 0.5;
	logPrint("PROBE after " + self.health + " " + isDefined(it) + "\n");
	if(isDefined(it))
	{
		self.health = max - 5;
		wait 0.5;
		logPrint("PROBE hurt " + self.health + " " + isDefined(it) + "\n");
	}
	wait 0.3;
}

watch(it)
{
	it waittill("trigger", who, second);
	logPrint("PROBE trigger " + who getEntityNumber() + " " + isDefined(second) + " item " + isDefined(it) + " health " + self.health + "\n");
}

nothing()
{
}
