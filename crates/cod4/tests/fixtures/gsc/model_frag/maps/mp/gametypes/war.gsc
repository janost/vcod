// A CoD4 gametype for the frags on a car capture (cod4-combat.md 10.2.4, run by
// tools/run_probe_cod4_gsc.sh): the one client lobs a frag every 5 s from one
// spot along one line, and the script stages what it meets on mp_crash: the
// map's destructible sedan as it stands, that car side on at a window, the same
// further off at a door, a sedan of its own that takes no damage on the first
// one's place, a plastic case, and a hovering helicopter's cockpit and hull. The
// client reads each `damage` of the map's car and the helicopters as a `PROBE`
// print. Each frag is taken away 3 s after its throw.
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
	precacheItem( "beretta_mp" );
	precacheItem( "frag_grenade_mp" );
	precacheModel( "body_mp_usmc_assault" );
	precacheModel( "vehicle_80s_sedan1_red_destructible_mp" );
	precacheModel( "com_plasticcase_beige_big" );
	precacheModel( "vehicle_cobra_helicopter_fly" );
	precacheItem( "cobra_20mm_mp" );
	// The probe client answers them under --team.
	precacheMenu( "team_marinesopfor" );
	precacheMenu( "changeclass" );
	// The stock scripts delete the map's old school weapons.
	pickups = getEntArray( "oldschool_pickup", "targetname" );
	for ( i = 0; i < pickups.size; i++ )
		pickups[i] delete();
	logPrint( "PROBE ready_done\n" );
}

nothing( a, b, c, d, e, f, g, h, i )
{
}

mapCar()
{
	cars = getEntArray( "destructible", "targetname" );
	for ( i = 0; i < cars.size; i++ )
		if ( distance( cars[i].origin, ( 408, 25, 130 ) ) < 8 )
			return cars[i];
}

hits( car )
{
	for ( ;; )
	{
		car waittill( "damage", damage, attacker, dir, point, type, model, tag, part, flags );
		// _destructible.gsc's own repeats of it name no part.
		if ( isDefined( part ) )
			self iprintln( "PROBE damage " + damage + " " + dir + " " + point + " " + type + " <" + model + "> <" + tag + "> <" + part + ">" );
	}
}

watch( frag )
{
	frag endon( "death" );
	for ( ;; )
	{
		logPrint( "PROBE frag " + getTime() + " " + frag.origin + "\n" );
		wait 0.05;
	}
}

lob( name )
{
	self setWeaponAmmoClip( "frag_grenade_mp", 1 );
	logPrint( "PROBE scene " + name + " " + getTime() + "\n" );
	self waittill( "grenade_fire", frag, weapon );
	level thread watch( frag );
	wait 3;
	frag delete();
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
	car = mapCar();
	at = car.origin;
	turn = car.angles;
	self spawn( ( 438, 285, 144 ), ( 0, 263, 0 ) );
	self setModel( "body_mp_usmc_assault" );
	self giveWeapon( "beretta_mp" );
	self setSpawnWeapon( "beretta_mp" );
	self giveWeapon( "frag_grenade_mp" );
	self switchToOffhand( "frag_grenade_mp" );
	self thread hits( car );
	self lob( "stock" );
	car.origin = at - ( 0, 60, 0 );
	car.angles = turn + ( 0, 114, 0 );
	self lob( "side" );
	car.origin = at - ( 0, 110, 0 );
	self lob( "low" );
	car.origin = at - ( 0, 0, 1000 );
	own = spawn( "script_model", at );
	own.angles = turn;
	own setModel( "vehicle_80s_sedan1_red_destructible_mp" );
	self lob( "closed" );
	own delete();
	crate = spawn( "script_model", at + ( -12, -90, 20 ) );
	crate setModel( "com_plasticcase_beige_big" );
	self lob( "case" );
	crate delete();
	// The spots put its glass, then its hull, in one step of the frag.
	heli = spawnHelicopter( self, ( 398.1, -20.15, 198.3 ), ( 0, 83, 0 ), "cobra_mp", "vehicle_cobra_helicopter_fly" );
	self thread hits( heli );
	self lob( "cockpit" );
	heli delete();
	heli = spawnHelicopter( self, ( 398.1, -40.15, 228.3 ), ( 0, 83, 0 ), "cobra_mp", "vehicle_cobra_helicopter_fly" );
	self thread hits( heli );
	self lob( "hull" );
	logPrint( "PROBE lobs_over\n" );
}
