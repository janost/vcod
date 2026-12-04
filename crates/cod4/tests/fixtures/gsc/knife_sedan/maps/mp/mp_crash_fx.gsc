// vcod's knife-on-a-sedan probe for mp_crash (docs/research/cod4-collision.md
// 3.4.1.5.2), loaded over the map's own effects script under an fs_game as
// the C4 blast probe (../c4_blast) is. The player named `shooter` (axis)
// stands still (cod4_probe --script idle); the one named `gunner` (allies)
// views him and taps the melee key every second from 5 s past his spawn
// (--script melee --aim-z Z, Z the dvar vcod_aimz). A second past the
// gunner's spawn the probe spawns a sedan script model with its long side
// to the gunner, 70 units off him at a spawn point, and stands the shooter
// past the car so the gunner's view, aimed Z over the shooter's origin,
// meets the car's side inside the melee's 64 units. The car is not open to
// damage until 7.5 s past the gunner's spawn (`shut`), then it is (`open`,
// health 100000). Every `damage` notify on the car is logged with the time,
// the gunner's origin and view, as is every frame's melee press.

main()
{
	precacheModel( "vehicle_80s_sedan1_red_destructible_mp" );
	level.aimz = getDvarFloat( "vcod_aimz" );
	level thread onConnect();
}

onConnect()
{
	for ( ;; )
	{
		level waittill( "connected", player );
		if ( player.name == "shooter" )
			level.shooter = player;
		else if ( player.name == "gunner" )
		{
			level.gunner = player;
			player thread onGunner();
		}
	}
}

onGunner()
{
	self endon( "disconnect" );
	self waittill( "spawned_player" );
	t0 = getTime();
	logPrint( "PROBE knifesedan spawned " + t0 + " " + self getEntityNumber() + " " + vecStr( self.origin ) + "\n" );
	wait 1;
	if ( !isDefined( level.shooter ) || level.shooter.sessionstate != "playing" )
	{
		logPrint( "PROBE knifesedan no_shooter\n" );
		return;
	}
	car = place();
	if ( !isDefined( car ) )
	{
		logPrint( "PROBE knifesedan no_line\n" );
		return;
	}
	car thread watchDamage();
	self thread watchView( t0 + 11500 );
	level.phase = "shut";
	while ( getTime() < t0 + 7500 )
		wait 0.05;
	car setCanDamage( true );
	car.health = 100000;
	level.phase = "open";
	logPrint( "PROBE knifesedan open " + getTime() + "\n" );
	while ( getTime() < t0 + 11500 )
		wait 0.05;
	logPrint( "PROBE knifesedan done\n" );
}

// Spawns the car and stands both players; the car, or undefined.
place()
{
	spots = getEntArray( "mp_tdm_spawn", "classname" );
	for ( i = 0; i < spots.size; i++ )
	{
		for ( k = 0; k < 16; k++ )
		{
			yaw = k * 22.5;
			d = ( cos( yaw ), sin( yaw ), 0 );
			e = ( 0 - sin( yaw ), cos( yaw ), 0 );
			g = floorAt( spots[i].origin, spots[i].origin[2] );
			if ( !isDefined( g ) )
				continue;
			c = floorAt( g + d * 70, g[2] );
			if ( !isDefined( c ) || distZ( c[2] - g[2] ) > 2 || !clear( c, d, e ) )
				continue;
			car = spawn( "script_model", c );
			car.angles = ( 0, yaw + 90, 0 );
			car setModel( "vehicle_80s_sedan1_red_destructible_mp" );
			wait 0.05;
			eye = g + ( 0, 0, 60 );
			r = bulletTrace( g + ( 0, 0, 35 ), c + ( 0, 0, 35 ), 0, level.gunner );
			if ( !isDefined( r["entity"] ) || r["entity"] != car )
			{
				car delete();
				continue;
			}
			p = r["position"];
			h = distance( ( p[0], p[1], 0 ), ( g[0], g[1], 0 ) );
			slope = ( eye[2] - p[2] ) / h;
			t = floorAt( g + d * ( ( eye[2] - g[2] - level.aimz ) / slope ), g[2] );
			if ( !isDefined( t ) )
			{
				car delete();
				continue;
			}
			t = floorAt( g + d * ( ( eye[2] - t[2] - level.aimz ) / slope ), t[2] );
			if ( !isDefined( t ) || distance( t, g ) < 150 )
			{
				car delete();
				continue;
			}
			aim = t + ( 0, 0, level.aimz );
			r = bulletTrace( eye, eye + vectorNormalize( aim - eye ) * 64, 0, level.gunner );
			if ( !isDefined( r["entity"] ) || r["entity"] != car )
			{
				car delete();
				continue;
			}
			level.shooter setOrigin( t );
			level.gunner setOrigin( g );
			logPrint( "PROBE knifesedan placed " + getTime() + " yaw " + yaw + " gunner " + vecStr( g ) + " shooter " + vecStr( t ) + " car " + car getEntityNumber() + " " + vecStr( car.origin ) + " " + vecStr( car.angles ) + " side " + vecStr( p ) + " reach " + ( r["fraction"] * 64 ) + " at " + vecStr( r["position"] ) + "\n" );
			return car;
		}
	}
	return undefined;
}

// True when lines at 10 and 50 over `c` reach a car's corners and ends:
// 110 along `e`, 45 along `d`.
clear( c, d, e )
{
	for ( z = 10; z <= 50; z += 40 )
	{
		o = c + ( 0, 0, z );
		for ( a = -1; a <= 1; a += 2 )
		{
			for ( b = -1; b <= 1; b += 2 )
			{
				if ( !bulletTracePassed( o, o + e * ( 110 * a ) + d * ( 45 * b ), 0, undefined ) )
					return false;
			}
		}
	}
	return true;
}

watchView( until )
{
	self endon( "disconnect" );
	was = false;
	while ( getTime() < until )
	{
		down = self meleeButtonPressed();
		if ( down && !was )
			logPrint( "PROBE knifesedan press " + getTime() + " " + level.phase + " " + vecStr( self.origin ) + " view " + vecStr( self getPlayerAngles() ) + "\n" );
		was = down;
		wait 0.05;
	}
}

watchDamage()
{
	self endon( "death" );
	for ( ;; )
	{
		self waittill( "damage", damage, attacker, dir, point, type, modelName, tagName, partName, iDFlags );
		who = "none";
		if ( isDefined( attacker ) && isPlayer( attacker ) )
			who = attacker.name;
		logPrint( "PROBE knifesedan damage " + getTime() + " " + level.phase + " " + damage + " " + who + " " + type + " " + vecStr( point ) + " dir " + vecStr( dir ) + " names " + modelName + "|" + tagName + "|" + partName + " flags " + iDFlags + " health " + self.health + "\n" );
	}
}

distZ( v )
{
	if ( v < 0 )
		return 0 - v;
	return v;
}

// The floor under `p` within 24 of `z`, or undefined.
floorAt( p, z )
{
	r = bulletTrace( ( p[0], p[1], z + 24 ), ( p[0], p[1], z - 24 ), 0, undefined );
	if ( r["fraction"] == 1 || isDefined( r["entity"] ) || r["normal"][2] < 0.9 )
		return undefined;
	if ( !bulletTracePassed( ( p[0], p[1], z + 24 ), ( p[0], p[1], z + 70 ), 0, undefined ) )
		return undefined;
	return r["position"];
}

vecStr( v )
{
	return v[0] + " " + v[1] + " " + v[2];
}
