// What a player takes by touch and with the use key (cod2-combat.md 6.3): the
// client stands still with an enfield and a thompson, and each step spawns one
// item: first at its feet, then, out of the touch's reach, 60 ahead at eye
// height, where it taps use once a second.
//   PROBE_GSC=crates/cod2/tests/fixtures/pickup/probe_takes.gsc \
//   tools/run_probe_cod2.sh uses mp_toujane -299 997 43 90 <out>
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
	precacheItem("enfield_mp");
	precacheItem("thompson_mp");
	precacheItem("mp40_mp");
	// No such file: the default weapon's, which takes the enfield's rounds.
	precacheItem("nosuch_mp");
	precacheItem("frag_grenade_american_mp");
	precacheItem("frag_grenade_german_mp");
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
	self giveWeapon("enfield_mp");
	self giveWeapon("thompson_mp");
	self setSpawnWeapon("enfield_mp");
	self setWeaponSlotAmmo("primary", 60);
	self setWeaponSlotAmmo("primaryb", 0);
	logPrint("PROBE spawned " + self.origin + "\n");
	wait 1;
	feet = (0, 0, 1);
	ahead = (0, 60, 60);
	// A grenade the player has not, rounds for it, full of it, full by the cap
	// the grenades share, a gun he has not, rounds for one he has.
	self step("weapon_frag_grenade_american_mp", feet, 2);
	self step("weapon_frag_grenade_american_mp", feet, 1);
	self step("weapon_frag_grenade_american_mp", feet, 1);
	self step("weapon_frag_grenade_german_mp", feet, 1);
	self step("weapon_mp40_mp", feet, 40);
	self step("weapon_thompson_mp", feet, 30);
	// With the use key: full by the cap, room for two, a gun whose rounds the
	// enfield fills, the same with room.
	self step("weapon_frag_grenade_german_mp", ahead, 1);
	self setWeaponClipAmmo("frag_grenade_american_mp", 1);
	self step("weapon_frag_grenade_german_mp", ahead, 1);
	self step("weapon_nosuch_mp", ahead, 20);
	self setWeaponSlotAmmo("primary", 30);
	self step("weapon_nosuch_mp", ahead, 20);
	logPrint("PROBE done\n");
}

step(class, off, count)
{
	it = spawn(class, self.origin + off, 1);
	it.count = count;
	logPrint("PROBE step " + class + " " + isDefined(it) + "\n");
	self thread watch(it);
	wait 1.05;
	logPrint("PROBE after " + isDefined(it) + "\n");
	if(isDefined(it))
		it delete();
	wait 0.05;
}

watch(it)
{
	it waittill("trigger", who, dropped);
	logPrint("PROBE trigger " + who getEntityNumber() + " " + isDefined(dropped) + "\n");
}

nothing()
{
}
