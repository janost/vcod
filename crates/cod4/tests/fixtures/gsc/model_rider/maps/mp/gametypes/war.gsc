// A CoD4 gametype for the moved model capture (cod4-pmove.md 21.4, run by
// tools/run_probe_cod4_gsc.sh): the one client stands in the hood of a sedan
// script model on mp_crash and throws a C4 down onto it. The script then moves
// the car up, along, round and nose down, swings it and lets it hop, each with
// a second verb over the running first, and at last writes its origin 20 up.
// Each phase logs `PROBE phase <name> <level time>` ahead of its verb, and each
// frame the C4's and the car's origin and angles.
main()
{
	// The map's _art.gsc reads it.
	level.script = getDvar( "mapname" );
	level.callbackStartGameType = ::startGameType;
	level.callbackPlayerConnect = ::playerConnect;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::nothing;
	level.callbackPlayerKilled = ::nothing;
	level.callbackPlayerLastStand = ::nothing;
}

startGameType()
{
	precacheItem( "c4_mp" );
	precacheModel( "body_mp_usmc_assault" );
	precacheModel( "vehicle_80s_sedan1_red_destructible_mp" );
	// The probe client answers them under --team.
	precacheMenu( "team_marinesopfor" );
	precacheMenu( "changeclass" );
	level.spot = ( 1400, -2200, 88.125 );
	// The stock scripts delete the map's old school weapons.
	pickups = getEntArray( "oldschool_pickup", "targetname" );
	for ( i = 0; i < pickups.size; i++ )
		pickups[i] delete();
	logPrint( "PROBE ready_done\n" );
}

nothing( a, b, c, d, e, f, g, h, i )
{
}

phase( name )
{
	logPrint( "PROBE phase " + name + " " + getTime() + "\n" );
}

watch( c4, car )
{
	for ( ;; )
	{
		logPrint( "PROBE c4 " + getTime() + " " + c4.origin + " " + c4.angles + " car " + car.origin + " " + car.angles + "\n" );
		wait 0.05;
	}
}

playerConnect()
{
	self waittill( "begin" );
	self.sessionteam = "none";
	self.sessionstate = "playing";
	self.spectatorclient = -1;
	self.archivetime = 0;
	self.psoffsettime = 0;
	self.statusicon = "";
	self.maxhealth = 100;
	self.health = 100;
	car = spawn( "script_model", level.spot - ( 75, 0, 0 ) );
	car setModel( "vehicle_80s_sedan1_red_destructible_mp" );
	self spawn( level.spot, ( 0, 0, 0 ) );
	self setModel( "body_mp_usmc_assault" );
	self giveWeapon( "c4_mp" );
	self setWeaponAmmoClip( "c4_mp", 1 );
	self setSpawnWeapon( "c4_mp" );
	self waittill( "grenade_fire", c4, name );
	level thread watch( c4, car );
	wait 1;
	phase( "up" );
	car moveZ( 24, 0.6 );
	wait 0.8;
	phase( "slide" );
	car moveX( 24, 0.6 );
	wait 0.8;
	phase( "turn" );
	car rotateYaw( 90, 0.6 );
	wait 0.8;
	phase( "tilt" );
	car rotatePitch( 10, 0.6 );
	wait 0.8;
	phase( "swing" );
	car rotateYaw( 30, 0.4 );
	wait 0.2;
	car rotateYaw( -30, 0.4 );
	wait 0.6;
	phase( "hop" );
	car moveZ( 16, 0.3, 0, 0.2 );
	wait 0.3;
	car moveZ( -16, 0.3, 0.1, 0.1 );
	wait 0.5;
	phase( "set" );
	car.origin = car.origin + ( 0, 0, 20 );
	wait 1;
	phase( "done" );
}
