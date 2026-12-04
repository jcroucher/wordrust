<?php
// Two pages; the site title the converted side sets too (goldens/setup.json).
update_option( 'blogname', 'Harbour' );
update_option( 'blogdescription', '' );
wp_insert_post( array( 'post_type' => 'page', 'post_title' => 'Opening night', 'post_name' => 'opening-night', 'post_status' => 'publish', 'post_content' => '<p>Doors at seven.</p>' ) );
wp_insert_post( array( 'post_type' => 'page', 'post_title' => 'Tickets', 'post_name' => 'tickets', 'post_status' => 'publish', 'post_content' => '<p>At the door.</p>' ) );
